/**
 * Settings — first-launch modal + panel behaviours.
 *
 * The bridge is mocked so we can drive Save/Test/Clear paths directly
 * and assert on the bridge calls. M13 acceptance criteria addressed
 * here:
 *  - #1: with no key, App renders blocking modal (covered in App-level
 *    smoke; here we cover the modal component itself).
 *  - #2: Test against a bad key surfaces the `"401 invalid x-api-key"`
 *    string verbatim, not an unhandled error.
 *  - #3: Clear transitions the UI back to first-launch state — the
 *    component invokes `onCleared`, which App.tsx wires to flipping
 *    `keyConfigured` back to `false`.
 *
 * Updated for the multi-provider abstraction: Save/Test now route
 * through `saveProviderSettings` / `testApiKeyFor` (provider-explicit), with
 * Anthropic as the default selection.
 */

import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";

const saveProviderSettingsMock = vi.fn();
const testApiKeyForMock = vi.fn();
const clearApiKeyForMock = vi.fn();
const setActiveProviderMock = vi.fn();
const hasApiKeyForMock = vi.fn();
const listModelsForMock = vi.fn();
const setActiveModelMock = vi.fn();
// Settings reconciles the dropdown against the backend on mount (#249).
// Empty means "the backend has no opinion", so the stored value stands
// and these tests see the behaviour they were written for.
const getActiveModelMock = vi.fn();
// Same reconciliation, for the provider (#225 §3). Empty means "the
// backend has no opinion", so the stored value stands and the existing
// tests below see the behaviour they were written for.
const getActiveProviderMock = vi.fn();
const getBaseUrlForMock = vi.fn();
const defaultBaseUrlForMock = vi.fn();
const getEffortForMock = vi.fn();
// The panel's foot line (#383). No runtime in this build is the answer a
// build from source gives (the installers carry one since v0.7.0).
const mlRuntimeStatusMock = vi.fn();

vi.mock("../lib/tauri-bridge", () => ({
  saveProviderSettings: (change: unknown) => saveProviderSettingsMock(change),
  testApiKeyFor: (
    provider: string,
    key: string,
    baseUrl?: string,
    model?: string,
  ) => testApiKeyForMock(provider, key, baseUrl, model),
  setActiveProvider: (provider: string) => setActiveProviderMock(provider),
  hasApiKeyFor: (provider: string) => hasApiKeyForMock(provider),
  setActiveModel: (provider: string, model: string) =>
    setActiveModelMock(provider, model),
  getActiveModel: (provider: string) => getActiveModelMock(provider),
  getActiveProvider: () => getActiveProviderMock(),
  listModelsFor: (provider: string, apiKey?: string) =>
    listModelsForMock(provider, apiKey),
  clearApiKeyFor: (provider: string) => clearApiKeyForMock(provider),
  getBaseUrlFor: (provider: string) => getBaseUrlForMock(provider),
  defaultBaseUrlFor: (provider: string) => defaultBaseUrlForMock(provider),
  getEffortFor: (provider: string) => getEffortForMock(provider),
  mlRuntimeStatus: () => mlRuntimeStatusMock(),
  // The Send crash reports row (#958), off in a build that cannot send.
  getCrashReports: () => Promise.resolve({ enabled: false, available: false }),
  setCrashReports: vi.fn(),
  // The Account tab's speech model row (#383): not downloaded, and nothing
  // to hear. Plain functions, so a test's `mockReset` leaves them alone.
  mlModelStatus: () =>
    Promise.resolve({
      model: "whisper-base",
      state: "not_downloaded",
      bytes: 0,
      size: 138_644_904,
    }),
  onMlModelProgress: () => Promise.resolve(() => undefined),
  downloadMlModel: vi.fn(),
  cancelMlModelDownload: vi.fn(),
  removeMlModel: vi.fn(),
}));

import { PROVIDER_STORAGE_KEY, Settings } from "../components/Settings";
import { keychainNotice } from "../lib/keychainNotice";
import { held } from "./held";

/** What the last Save sent: the one call every field goes in (ADR 0005). */
function lastSave(): {
  provider: string;
  key?: string;
  model?: string;
  baseUrl?: string;
  effort?: string;
} {
  const calls = saveProviderSettingsMock.mock.calls;
  return calls[calls.length - 1][0];
}

describe("Settings", () => {
  beforeEach(() => {
    saveProviderSettingsMock.mockReset().mockResolvedValue(undefined);
    testApiKeyForMock
      .mockReset()
      .mockResolvedValue({ model: "claude-sonnet-5-6", toolsOk: true, detail: null });
    clearApiKeyForMock.mockReset().mockResolvedValue(undefined);
    setActiveProviderMock.mockReset().mockResolvedValue(undefined);
    hasApiKeyForMock.mockReset().mockResolvedValue(true);
    setActiveModelMock.mockReset().mockResolvedValue(undefined);
    getActiveModelMock.mockReset().mockResolvedValue("");
    getActiveProviderMock.mockReset().mockResolvedValue("");
    listModelsForMock
      .mockReset()
      .mockResolvedValue({ models: [], source: "live", notice: null });
    getBaseUrlForMock.mockReset().mockResolvedValue(null);
    defaultBaseUrlForMock
      .mockReset()
      .mockResolvedValue("https://api.anthropic.com");
    getEffortForMock.mockReset().mockResolvedValue(null);
    mlRuntimeStatusMock
      .mockReset()
      .mockResolvedValue({ state: "missing", searched: [] });
    window.localStorage.clear();
  });

  it("disables Save when the key field is empty", () => {
    render(<Settings mode="blocking" onSaved={vi.fn()} />);
    const save = screen.getByTestId("settings-save-button");
    expect(save).toBeDisabled();
  });

  /**
   * The blocking dialog covers the app's banner, and it is where a user
   * whose key went with the last reboot is standing (#394). So it says
   * where saved keys go, in the same words.
   */
  it("shows the storage warning it is given, and nothing when it is not", async () => {
    const { unmount } = render(
      <Settings
        mode="blocking"
        onSaved={vi.fn()}
        storageWarning="kept only until restart"
      />,
    );
    expect(await screen.findByTestId("settings-storage-warning")).toHaveTextContent(
      "kept only until restart",
    );
    unmount();

    render(<Settings mode="blocking" onSaved={vi.fn()} />);
    await screen.findByTestId("settings-provider-picker");
    expect(screen.queryByTestId("settings-storage-warning")).toBeNull();
  });

  it("saves a base URL with the key in one call, so the rebuilt agent uses it", async () => {
    const user = userEvent.setup();
    render(<Settings mode="blocking" onSaved={vi.fn()} />);

    await user.type(
      screen.getByTestId("settings-base-url-input"),
      "http://localhost:1234/v1",
    );
    await user.type(screen.getByTestId("settings-key-input"), "sk-ant-good");
    await user.click(screen.getByTestId("settings-save-button"));

    // One call: the backend writes the URL before the key and rebuilds the
    // agent once, so the agent is never built against the old endpoint.
    expect(saveProviderSettingsMock).toHaveBeenCalledTimes(1);
    expect(lastSave()).toMatchObject({
      provider: "anthropic",
      key: "sk-ant-good",
      baseUrl: "http://localhost:1234/v1",
    });
  });

  it("shows the provider's own endpoint as the placeholder", async () => {
    defaultBaseUrlForMock.mockResolvedValue("http://localhost:11434/v1");
    render(<Settings mode="blocking" onSaved={vi.fn()} />);

    const input = await screen.findByTestId("settings-base-url-input");
    await waitFor(() =>
      expect(input).toHaveAttribute("placeholder", "http://localhost:11434/v1"),
    );
  });

  it("prefills an override that was already saved", async () => {
    getBaseUrlForMock.mockResolvedValue("https://gateway.internal/v1");
    render(<Settings mode="blocking" onSaved={vi.fn()} />);

    const input = await screen.findByTestId("settings-base-url-input");
    await waitFor(() => expect(input).toHaveValue("https://gateway.internal/v1"));
  });

  it("saves the key for the active provider and calls onSaved when Save is clicked with a non-empty key", async () => {
    const onSaved = vi.fn();
    const user = userEvent.setup();
    render(<Settings mode="blocking" onSaved={onSaved} />);

    await user.type(screen.getByTestId("settings-key-input"), "sk-ant-good");
    await user.click(screen.getByTestId("settings-save-button"));

    expect(lastSave()).toMatchObject({ provider: "anthropic", key: "sk-ant-good" });
    // Input should be wiped after a successful save so the key does not
    // linger in component state. The save is awaited inside the click
    // handler, so the wipe is drawn some time after the click resolves.
    await waitFor(() =>
      expect(screen.getByTestId("settings-key-input")).toHaveValue(""),
    );
    expect(onSaved).toHaveBeenCalledTimes(1);
  });

  it("shows the verbatim error from testApiKey on a failed Test", async () => {
    testApiKeyForMock.mockRejectedValueOnce("401 invalid x-api-key");
    const user = userEvent.setup();
    render(<Settings mode="blocking" onSaved={vi.fn()} />);

    await user.type(screen.getByTestId("settings-key-input"), "sk-ant-bad");
    await user.click(screen.getByTestId("settings-test-button"));

    const err = await screen.findByTestId("settings-test-error");
    expect(err.textContent).toContain("401 invalid x-api-key");
    // Sanity: this is rendered as an alert, not an unhandled-error
    // overlay or throw.
    expect(err).toHaveAttribute("role", "alert");
  });

  it("shows a green confirmation when Test succeeds", async () => {
    const user = userEvent.setup();
    render(<Settings mode="blocking" onSaved={vi.fn()} />);

    await user.type(screen.getByTestId("settings-key-input"), "sk-ant-good");
    await user.click(screen.getByTestId("settings-test-button"));

    expect(await screen.findByTestId("settings-test-ok")).toBeInTheDocument();
    expect(testApiKeyForMock).toHaveBeenCalledWith(
      "anthropic",
      "sk-ant-good",
      undefined,
      "claude-sonnet-5-6",
    );
  });

  /**
   * The middle state. A model that connects but ignores tools passes the
   * old reachability test and then fails on the first edit — the panel
   * has to say so, and say which model is at fault, rather than showing
   * a green tick.
   */
  it("warns instead of confirming when the model cannot call tools", async () => {
    testApiKeyForMock.mockResolvedValueOnce({
      model: "gemma-2-9b",
      toolsOk: false,
      detail: "Sure, ok = true.",
    });
    const user = userEvent.setup();
    render(<Settings mode="blocking" onSaved={vi.fn()} />);

    await user.type(screen.getByTestId("settings-key-input"), "sk-ant-good");
    await user.click(screen.getByTestId("settings-test-button"));

    const warn = await screen.findByTestId("settings-test-no-tools");
    expect(warn.textContent).toContain("gemma-2-9b");
    expect(warn.textContent).toMatch(/editing will not work/i);
    expect(warn.textContent).toContain("Sure, ok = true.");
    expect(screen.queryByTestId("settings-test-ok")).toBeNull();
    expect(screen.queryByTestId("settings-test-error")).toBeNull();
  });

  /**
   * Test has to probe the endpoint that is on screen. It used to probe
   * the provider's default, so testing a local server reported on a
   * server the user was not about to use.
   */
  it("tests the typed base URL and model, not the saved ones", async () => {
    const user = userEvent.setup();
    render(<Settings mode="blocking" onSaved={vi.fn()} />);

    await user.type(
      screen.getByTestId("settings-base-url-input"),
      "http://localhost:1234/v1",
    );
    await user.clear(screen.getByTestId("settings-model-input"));
    await user.type(screen.getByTestId("settings-model-input"), "local-model");
    await user.type(screen.getByTestId("settings-key-input"), "sk-ant-good");
    await user.click(screen.getByTestId("settings-test-button"));

    await waitFor(() =>
      expect(testApiKeyForMock).toHaveBeenCalledWith(
        "anthropic",
        "sk-ant-good",
        "http://localhost:1234/v1",
        "local-model",
      ),
    );
  });

  it("renders Clear only in panel mode and triggers onCleared", async () => {
    const onCleared = vi.fn();
    const user = userEvent.setup();
    const { rerender } = render(
      <Settings mode="blocking" onSaved={vi.fn()} onCleared={onCleared} />,
    );
    expect(screen.queryByTestId("settings-clear-button")).toBeNull();

    rerender(
      <Settings
        mode="panel"
        onSaved={vi.fn()}
        onClose={vi.fn()}
        onCleared={onCleared}
      />,
    );
    await user.click(screen.getByTestId("settings-clear-button"));

    // Clears the provider on screen, by name. It used to call an
    // argument-less clear, which resolved the slot from the *backend's*
    // active provider — so deleting a credential depended on the UI and the
    // backend agreeing which provider is current, and they have two
    // sources of truth for that (#225 §3).
    expect(clearApiKeyForMock).toHaveBeenCalledTimes(1);
    expect(clearApiKeyForMock).toHaveBeenCalledWith("anthropic");
    expect(onCleared).toHaveBeenCalledTimes(1);
  });

  it("persists the model selection to per-provider localStorage", async () => {
    const user = userEvent.setup();
    render(<Settings mode="panel" onSaved={vi.fn()} onClose={vi.fn()} />);

    // The model picker is now a free-form combo (text input + datalist)
    // so users can type any id, and we store per-provider.
    await user.clear(screen.getByTestId("settings-model-input"));
    await user.type(
      screen.getByTestId("settings-model-input"),
      "claude-haiku-4-5",
    );
    expect(window.localStorage.getItem("edytlab.model.anthropic")).toBe(
      "claude-haiku-4-5",
    );
  });

  // ---- The dropdown reflects the agent, not just this browser (#249) ----
  //
  // The model lived only in memory on the Rust side and nothing
  // re-pushed it at startup, so after a restart the agent ran the
  // provider default while this control went on displaying the user's
  // pick from localStorage. Nothing ever read `get_active_model` back,
  // so the disagreement was invisible.

  it("shows what the agent is configured with, not the stale stored value", async () => {
    window.localStorage.setItem("edytlab.model.anthropic", "stale-pick");
    getActiveModelMock.mockResolvedValue("claude-opus-5");

    render(<Settings mode="panel" onSaved={vi.fn()} onClose={vi.fn()} />);

    await waitFor(() =>
      expect(screen.getByTestId("settings-model-input")).toHaveValue(
        "claude-opus-5",
      ),
    );
    // And the stored value is reconciled, so the next mount agrees
    // before the IPC even resolves.
    expect(window.localStorage.getItem("edytlab.model.anthropic")).toBe(
      "claude-opus-5",
    );
  });

  it("keeps the stored value when the backend has no opinion yet", async () => {
    window.localStorage.setItem("edytlab.model.anthropic", "my-pick");
    const read = held<string>();
    getActiveModelMock.mockReturnValue(read.promise);

    render(<Settings mode="panel" onSaved={vi.fn()} onClose={vi.fn()} />);

    await waitFor(() => expect(getActiveModelMock).toHaveBeenCalled());
    await read.resolve("");
    expect(screen.getByTestId("settings-model-input")).toHaveValue("my-pick");
  });

  // The same disagreement, one line above the model's (#225 §3). The
  // radio group read localStorage alone and nothing ever called
  // `get_active_provider`, so Settings could show one provider while
  // the agent answered on another — and the model list, base URL,
  // Test and Clear in this panel all key off the one on screen.

  it("selects the agent's provider, not the stale stored one", async () => {
    window.localStorage.setItem(PROVIDER_STORAGE_KEY, "anthropic");
    getActiveProviderMock.mockResolvedValue("openai");

    render(<Settings mode="panel" onSaved={vi.fn()} onClose={vi.fn()} />);

    // The OpenAI placeholder is only rendered while OpenAI is selected.
    // And the stored value is reconciled, so the next mount agrees
    // before the IPC even resolves. Both inside the wait: the value is
    // written by an effect, which React runs after the draw — asserting
    // it once the placeholder showed failed on Windows CI whenever the
    // effect had not run yet.
    await waitFor(() => {
      expect(screen.getByPlaceholderText("sk-...")).toBeInTheDocument();
      expect(window.localStorage.getItem(PROVIDER_STORAGE_KEY)).toBe("openai");
    });
  });

  it("keeps the stored provider when the backend has no opinion", async () => {
    window.localStorage.setItem(PROVIDER_STORAGE_KEY, "groq");
    const read = held<string>();
    getActiveProviderMock.mockReturnValue(read.promise);

    render(<Settings mode="panel" onSaved={vi.fn()} onClose={vi.fn()} />);

    await waitFor(() => expect(getActiveProviderMock).toHaveBeenCalled());
    await read.resolve("");
    expect(screen.getByPlaceholderText("gsk_...")).toBeInTheDocument();
  });

  it("ignores a provider id this build does not offer", async () => {
    // Leaving it selected would light no radio at all, and every
    // keyed-off-provider control would address a provider with no row.
    window.localStorage.setItem(PROVIDER_STORAGE_KEY, "groq");
    const read = held<string>();
    getActiveProviderMock.mockReturnValue(read.promise);

    render(<Settings mode="panel" onSaved={vi.fn()} onClose={vi.fn()} />);

    await waitFor(() => expect(getActiveProviderMock).toHaveBeenCalled());
    await read.resolve("mistral");
    expect(screen.getByPlaceholderText("gsk_...")).toBeInTheDocument();
  });

  it("does not undo a selection made while the read is in flight", async () => {
    // The race Copilot raised on #324. `cancelled` only covers
    // unmount, so a click landing before the hydration resolves was
    // snapped back to the value that read before it happened —
    // discarding a selection the backend had already been told about.
    const user = userEvent.setup();
    window.localStorage.setItem(PROVIDER_STORAGE_KEY, "anthropic");

    const read = held<string>();
    getActiveProviderMock.mockReturnValue(read.promise);

    render(<Settings mode="panel" onSaved={vi.fn()} onClose={vi.fn()} />);
    await waitFor(() => expect(getActiveProviderMock).toHaveBeenCalled());

    // The user picks Groq while the read is still pending.
    await user.click(screen.getByTestId("settings-provider-groq"));
    await waitFor(() =>
      expect(setActiveProviderMock).toHaveBeenCalledWith("groq"),
    );

    // The read now lands, carrying what was true before the click.
    await read.resolve("anthropic");

    // Groq stays selected: its key field is the one on screen.
    expect(screen.getByPlaceholderText("gsk_...")).toBeInTheDocument();
    expect(window.localStorage.getItem(PROVIDER_STORAGE_KEY)).toBe("groq");
  });

  it("falls back to the stored provider when the backend call fails", async () => {
    window.localStorage.setItem(PROVIDER_STORAGE_KEY, "groq");
    const read = held<string>();
    getActiveProviderMock.mockReturnValue(read.promise);

    render(<Settings mode="panel" onSaved={vi.fn()} onClose={vi.fn()} />);

    await waitFor(() => expect(getActiveProviderMock).toHaveBeenCalled());
    await read.reject(new Error("ipc down"));
    expect(screen.getByPlaceholderText("gsk_...")).toBeInTheDocument();
  });

  /// A failed selection means the dropdown and the agent disagree —
  /// the one state worth saying out loud. It used to be swallowed.
  it("reports a failure to select the model instead of swallowing it", async () => {
    const user = userEvent.setup();
    setActiveModelMock.mockRejectedValue(new Error("keychain locked"));

    render(<Settings mode="panel" onSaved={vi.fn()} onClose={vi.fn()} />);
    await user.clear(screen.getByTestId("settings-model-input"));
    await user.type(screen.getByTestId("settings-model-input"), "x");

    await waitFor(() =>
      expect(screen.getByText(/keychain locked/i)).toBeInTheDocument(),
    );
  });

  // ---- Switching provider must not kill the agent silently (#250) ----
  //
  // Selecting a radio activates the provider immediately and rebuilds
  // the agent, which sets it to None when the new provider needs a key
  // and none is stored. Nothing said so: `has_api_key` was read once on
  // mount, and `has_api_key_for` — written for exactly this — had no
  // caller. The user clicked a radio to look at a model list and found
  // out at the next chat message.

  it("warns when the newly selected provider has no key stored", async () => {
    const user = userEvent.setup();
    hasApiKeyForMock.mockResolvedValue(false);
    render(<Settings mode="panel" onSaved={vi.fn()} onClose={vi.fn()} />);

    await user.click(screen.getByTestId("settings-provider-groq"));

    expect(hasApiKeyForMock).toHaveBeenCalledWith("groq");
    await waitFor(() =>
      expect(screen.getByText(/no api key stored/i)).toBeInTheDocument(),
    );
  });

  it("tells the parent the agent is now unconfigured", async () => {
    const user = userEvent.setup();
    hasApiKeyForMock.mockResolvedValue(false);
    const onProviderChanged = vi.fn();
    render(
      <Settings
        mode="panel"
        onSaved={vi.fn()}
        onClose={vi.fn()}
        onProviderChanged={onProviderChanged}
      />,
    );

    await user.click(screen.getByTestId("settings-provider-groq"));

    await waitFor(() => expect(onProviderChanged).toHaveBeenCalledWith(false));
  });

  it("does not warn when the provider already has a key", async () => {
    const user = userEvent.setup();
    const hasKey = held<boolean>();
    hasApiKeyForMock.mockReturnValue(hasKey.promise);
    const onProviderChanged = vi.fn();
    render(
      <Settings
        mode="panel"
        onSaved={vi.fn()}
        onClose={vi.fn()}
        onProviderChanged={onProviderChanged}
      />,
    );

    await user.click(screen.getByTestId("settings-provider-groq"));
    await waitFor(() => expect(hasApiKeyForMock).toHaveBeenCalledWith("groq"));
    // Answered inside `act`, so the warning — if there were one — is
    // drawn before the check below, not after it.
    await hasKey.resolve(true);

    expect(onProviderChanged).toHaveBeenCalledWith(true);
    expect(screen.queryByText(/no api key stored/i)).not.toBeInTheDocument();
  });

  /// Ollama needs no key, so switching to it is never a deactivation —
  /// warning there would train the user to ignore the warning.
  it("does not warn for a provider that needs no key", async () => {
    const user = userEvent.setup();
    const hasKey = held<boolean>();
    hasApiKeyForMock.mockReturnValue(hasKey.promise);
    const onProviderChanged = vi.fn();
    render(
      <Settings
        mode="panel"
        onSaved={vi.fn()}
        onClose={vi.fn()}
        onProviderChanged={onProviderChanged}
      />,
    );

    await user.click(screen.getByTestId("settings-provider-ollama"));
    await waitFor(() => expect(hasApiKeyForMock).toHaveBeenCalledWith("ollama"));
    await hasKey.resolve(false);

    expect(onProviderChanged).toHaveBeenCalledWith(true);
    expect(screen.queryByText(/no api key stored/i)).not.toBeInTheDocument();
  });

  // ---- Reasoning effort (#442) -------------------------------------

  it("offers a reasoning effort for Anthropic, from the model's default up to max", async () => {
    render(<Settings mode="blocking" onSaved={vi.fn()} />);

    const select = await screen.findByTestId("settings-effort-select");
    expect(select).toHaveValue("");
    const options = Array.from(select.querySelectorAll("option")).map((o) => [
      o.getAttribute("value"),
      o.textContent,
    ]);
    expect(options).toEqual([
      ["", "Default (model's own)"],
      ["low", "Low"],
      ["medium", "Medium"],
      ["high", "High"],
      ["xhigh", "Extra high"],
      ["max", "Max"],
    ]);
    // The cost of turning it up is said where the choice is made.
    expect(screen.getByTestId("settings-effort-hint").textContent).toMatch(
      /slower.*more tokens/i,
    );
  });

  it("offers no reasoning effort for any other provider", async () => {
    const user = userEvent.setup();
    render(<Settings mode="panel" onSaved={vi.fn()} onClose={vi.fn()} />);
    expect(await screen.findByTestId("settings-effort-select")).toBeInTheDocument();

    for (const id of ["openrouter", "openai", "groq", "gemini", "ollama"]) {
      await user.click(screen.getByTestId(`settings-provider-${id}`));
      await waitFor(() =>
        expect(setActiveProviderMock).toHaveBeenCalledWith(id),
      );
      expect(
        screen.queryByTestId("settings-effort-select"),
        `${id} must not show the setting`,
      ).toBeNull();
    }
    // And back again: it returns for Anthropic.
    await user.click(screen.getByTestId("settings-provider-anthropic"));
    expect(await screen.findByTestId("settings-effort-select")).toBeInTheDocument();
    // Only Anthropic's stored level was ever read.
    expect(getEffortForMock.mock.calls.every(([p]) => p === "anthropic")).toBe(true);
  });

  it("shows the level that was already saved", async () => {
    getEffortForMock.mockResolvedValue("xhigh");
    render(<Settings mode="blocking" onSaved={vi.fn()} />);

    const select = await screen.findByTestId("settings-effort-select");
    await waitFor(() => expect(select).toHaveValue("xhigh"));
    expect(getEffortForMock).toHaveBeenCalledWith("anthropic");
  });

  it("saves the chosen level with the other settings, in the one call", async () => {
    const user = userEvent.setup();
    const onSaved = vi.fn();
    render(<Settings mode="blocking" onSaved={onSaved} />);

    await user.selectOptions(
      await screen.findByTestId("settings-effort-select"),
      "high",
    );
    await user.type(screen.getByTestId("settings-key-input"), "sk-ant-good");
    await user.click(screen.getByTestId("settings-save-button"));

    await waitFor(() => expect(onSaved).toHaveBeenCalledTimes(1));
    expect(saveProviderSettingsMock).toHaveBeenCalledTimes(1);
    expect(lastSave()).toMatchObject({
      provider: "anthropic",
      key: "sk-ant-good",
      effort: "high",
    });
  });

  it("clears a saved level when Default is picked", async () => {
    getEffortForMock.mockResolvedValue("max");
    const user = userEvent.setup();
    const onSaved = vi.fn();
    render(<Settings mode="blocking" onSaved={onSaved} />);

    const select = await screen.findByTestId("settings-effort-select");
    await waitFor(() => expect(select).toHaveValue("max"));
    await user.selectOptions(select, "");
    expect(select).toHaveValue("");

    await user.type(screen.getByTestId("settings-key-input"), "sk-ant-good");
    await user.click(screen.getByTestId("settings-save-button"));

    await waitFor(() => expect(onSaved).toHaveBeenCalledTimes(1));
    // "" is what the backend reads as "delete the slot".
    expect(lastSave()).toMatchObject({ provider: "anthropic", effort: "" });
  });

  it("does not touch the effort setting when saving another provider", async () => {
    const user = userEvent.setup();
    const onSaved = vi.fn();
    render(<Settings mode="panel" onSaved={onSaved} onClose={vi.fn()} />);

    await user.click(screen.getByTestId("settings-provider-groq"));
    await waitFor(() => expect(setActiveProviderMock).toHaveBeenCalledWith("groq"));
    await user.type(screen.getByTestId("settings-key-input"), "gsk_good");
    await user.click(screen.getByTestId("settings-save-button"));

    await waitFor(() => expect(onSaved).toHaveBeenCalledTimes(1));
    expect(lastSave().effort).toBeUndefined();
  });

  it("still opens, on Default, when the stored level cannot be read", async () => {
    getEffortForMock.mockRejectedValue(new Error("ipc down"));
    render(<Settings mode="blocking" onSaved={vi.fn()} />);

    const select = await screen.findByTestId("settings-effort-select");
    await waitFor(() => expect(getEffortForMock).toHaveBeenCalled());
    expect(select).toHaveValue("");
  });

  /**
   * The bug (#497 item 1): after a startup the keychain refused, the base
   * URL and the level read as "nothing stored", and Save then sent a
   * blank URL and a null level, which delete the stored values. A user
   * who dismissed the startup prompts and accepted the one Save raises
   * lost both.
   */
  it("leaves a stored base URL and level alone when they could not be read", async () => {
    getBaseUrlForMock.mockRejectedValue("the system keychain could not be read: locked");
    getEffortForMock.mockRejectedValue("the system keychain could not be read: locked");
    const user = userEvent.setup();
    const onSaved = vi.fn();
    render(<Settings mode="panel" onSaved={onSaved} onClose={vi.fn()} />);
    await waitFor(() => expect(getEffortForMock).toHaveBeenCalled());
    await waitFor(() => expect(getBaseUrlForMock).toHaveBeenCalled());

    await user.type(screen.getByTestId("settings-key-input"), "sk-ant-good");
    await user.click(screen.getByTestId("settings-save-button"));

    await waitFor(() => expect(onSaved).toHaveBeenCalledTimes(1));
    expect(lastSave()).toMatchObject({ provider: "anthropic", key: "sk-ant-good" });
    expect(lastSave().baseUrl).toBeUndefined();
    expect(lastSave().effort).toBeUndefined();
  });

  /**
   * The same hole without a failure: Save before the reads have answered
   * wrote a blank URL over whatever they were about to say.
   */
  it("leaves a stored base URL and level alone when Save comes before they were read", async () => {
    const url = held<string | null>();
    const level = held<string | null>();
    getBaseUrlForMock.mockReturnValue(url.promise);
    getEffortForMock.mockReturnValue(level.promise);
    const user = userEvent.setup();
    const onSaved = vi.fn();
    render(<Settings mode="panel" onSaved={onSaved} onClose={vi.fn()} />);
    await waitFor(() => expect(getEffortForMock).toHaveBeenCalled());

    await user.type(screen.getByTestId("settings-key-input"), "sk-ant-good");
    await user.click(screen.getByTestId("settings-save-button"));

    await waitFor(() => expect(onSaved).toHaveBeenCalledTimes(1));
    expect(lastSave().baseUrl).toBeUndefined();
    expect(lastSave().effort).toBeUndefined();
    await url.resolve("https://gateway.internal/v1");
    await level.resolve("high");
  });

  /** The field says why it is blank, so an empty box is not read as "none". */
  it("says which settings could not be read, and why", async () => {
    getBaseUrlForMock.mockRejectedValue("locked");
    getEffortForMock.mockRejectedValue("locked");
    render(<Settings mode="panel" onSaved={vi.fn()} onClose={vi.fn()} />);

    const url = await screen.findByTestId("settings-base-url-unread");
    expect(url).toHaveTextContent("Save leaves it as it is");
    expect(url).toHaveTextContent("locked");
    expect(await screen.findByTestId("settings-effort-unread")).toHaveTextContent(
      "locked",
    );
  });

  it("shows no such note when both were read", async () => {
    getBaseUrlForMock.mockResolvedValue("https://gateway.internal/v1");
    getEffortForMock.mockResolvedValue("high");
    render(<Settings mode="panel" onSaved={vi.fn()} onClose={vi.fn()} />);

    await waitFor(() =>
      expect(screen.getByTestId("settings-effort-select")).toHaveValue("high"),
    );
    expect(screen.queryByTestId("settings-base-url-unread")).toBeNull();
    expect(screen.queryByTestId("settings-effort-unread")).toBeNull();
  });

  /**
   * Typing over a field that could not be read is a decision, not an
   * accident: Save writes it, and the note about leaving it alone goes.
   */
  it("still saves a base URL and level the user set after their read failed", async () => {
    getBaseUrlForMock.mockRejectedValue("locked");
    getEffortForMock.mockRejectedValue("locked");
    const user = userEvent.setup();
    const onSaved = vi.fn();
    render(<Settings mode="panel" onSaved={onSaved} onClose={vi.fn()} />);
    await screen.findByTestId("settings-base-url-unread");

    await user.type(
      screen.getByTestId("settings-base-url-input"),
      "http://localhost:1234/v1",
    );
    await user.selectOptions(screen.getByTestId("settings-effort-select"), "low");
    expect(screen.queryByTestId("settings-base-url-unread")).toBeNull();
    expect(screen.queryByTestId("settings-effort-unread")).toBeNull();
    await user.type(screen.getByTestId("settings-key-input"), "sk-ant-good");
    await user.click(screen.getByTestId("settings-save-button"));

    await waitFor(() => expect(onSaved).toHaveBeenCalledTimes(1));
    expect(lastSave()).toMatchObject({
      provider: "anthropic",
      baseUrl: "http://localhost:1234/v1",
      effort: "low",
    });
  });

  /** A read that worked and found nothing is "no override": clearing it is a write. */
  it("still clears a base URL that was read and then emptied", async () => {
    getBaseUrlForMock.mockResolvedValue("https://gateway.internal/v1");
    const user = userEvent.setup();
    const onSaved = vi.fn();
    render(<Settings mode="panel" onSaved={onSaved} onClose={vi.fn()} />);
    const input = await screen.findByTestId("settings-base-url-input");
    await waitFor(() => expect(input).toHaveValue("https://gateway.internal/v1"));

    await user.clear(input);
    await user.type(screen.getByTestId("settings-key-input"), "sk-ant-good");
    await user.click(screen.getByTestId("settings-save-button"));

    await waitFor(() => expect(onSaved).toHaveBeenCalledTimes(1));
    expect(lastSave()).toMatchObject({ provider: "anthropic", baseUrl: "" });
  });

  /** Another provider's URL must not be saved under this one while its own is being read. */
  it("does not carry a base URL across a provider switch before the new one is read", async () => {
    getBaseUrlForMock.mockImplementation((p: string) =>
      p === "anthropic"
        ? Promise.resolve("https://gateway.internal/v1")
        : new Promise(() => undefined),
    );
    const user = userEvent.setup();
    const onSaved = vi.fn();
    render(<Settings mode="panel" onSaved={onSaved} onClose={vi.fn()} />);
    const input = await screen.findByTestId("settings-base-url-input");
    await waitFor(() => expect(input).toHaveValue("https://gateway.internal/v1"));

    await user.click(screen.getByTestId("settings-provider-groq"));
    await waitFor(() => expect(input).toHaveValue(""));
    await user.type(screen.getByTestId("settings-key-input"), "gsk_good");
    await user.click(screen.getByTestId("settings-save-button"));

    await waitFor(() => expect(onSaved).toHaveBeenCalledTimes(1));
    expect(lastSave().baseUrl).toBeUndefined();
  });

  it("reports a failure to save the level instead of swallowing it", async () => {
    saveProviderSettingsMock.mockRejectedValue("unknown reasoning effort `x`");
    const user = userEvent.setup();
    const onSaved = vi.fn();
    render(<Settings mode="blocking" onSaved={onSaved} />);

    await user.selectOptions(
      await screen.findByTestId("settings-effort-select"),
      "low",
    );
    await user.type(screen.getByTestId("settings-key-input"), "sk-ant-good");
    await user.click(screen.getByTestId("settings-save-button"));

    expect((await screen.findByTestId("settings-save-error")).textContent).toContain(
      "unknown reasoning effort",
    );
    expect(onSaved).not.toHaveBeenCalled();
  });

  // ---- The model field, same class as the base URL and level (#497) ----

  /**
   * The bug: after a startup the keychain refused, the chosen model was
   * never restored, `get_active_model` answered "" as if none were chosen,
   * and the field showed what this browser remembered or the provider's
   * default. Save wrote that over the model that is stored.
   */
  it("leaves the stored model alone when it could not be read", async () => {
    window.localStorage.setItem("edytlab.model.anthropic", "remembered-here");
    getActiveModelMock.mockRejectedValue("the keychain refused access at launch");
    const user = userEvent.setup();
    const onSaved = vi.fn();
    render(<Settings mode="panel" onSaved={onSaved} onClose={vi.fn()} />);
    await screen.findByTestId("settings-model-unread");

    await user.type(screen.getByTestId("settings-key-input"), "sk-ant-good");
    await user.click(screen.getByTestId("settings-save-button"));

    await waitFor(() => expect(onSaved).toHaveBeenCalledTimes(1));
    expect(lastSave()).toMatchObject({ provider: "anthropic", key: "sk-ant-good" });
    expect(lastSave().model).toBeUndefined();
  });

  /** The same hole without a failure: Save before the read has answered. */
  it("leaves the stored model alone when Save comes before it was read", async () => {
    const read = held<string>();
    getActiveModelMock.mockReturnValue(read.promise);
    const user = userEvent.setup();
    const onSaved = vi.fn();
    render(<Settings mode="panel" onSaved={onSaved} onClose={vi.fn()} />);
    await waitFor(() => expect(getActiveModelMock).toHaveBeenCalled());

    await user.type(screen.getByTestId("settings-key-input"), "sk-ant-good");
    await user.click(screen.getByTestId("settings-save-button"));

    await waitFor(() => expect(onSaved).toHaveBeenCalledTimes(1));
    expect(lastSave().model).toBeUndefined();
    await read.resolve("claude-opus-5");
  });

  it("says the model could not be read, and why", async () => {
    getActiveModelMock.mockRejectedValue("locked");
    render(<Settings mode="panel" onSaved={vi.fn()} onClose={vi.fn()} />);

    const note = await screen.findByTestId("settings-model-unread");
    expect(note).toHaveTextContent("Save leaves it as it is");
    expect(note).toHaveTextContent("locked");
  });

  it("shows no such note when the model was read, or none was chosen", async () => {
    getActiveModelMock.mockResolvedValue("claude-opus-5");
    const { unmount } = render(
      <Settings mode="panel" onSaved={vi.fn()} onClose={vi.fn()} />,
    );
    await waitFor(() =>
      expect(screen.getByTestId("settings-model-input")).toHaveValue("claude-opus-5"),
    );
    expect(screen.queryByTestId("settings-model-unread")).toBeNull();
    unmount();

    getActiveModelMock.mockReset().mockResolvedValue("");
    render(<Settings mode="panel" onSaved={vi.fn()} onClose={vi.fn()} />);
    await waitFor(() => expect(getActiveModelMock).toHaveBeenCalled());
    expect(screen.queryByTestId("settings-model-unread")).toBeNull();
  });

  /**
   * A read that worked and found nothing chosen is not a failure: what the
   * field shows is the user's to save, as it always was.
   */
  it("still saves the model on screen when none was chosen yet", async () => {
    window.localStorage.setItem("edytlab.model.anthropic", "remembered-here");
    const user = userEvent.setup();
    const onSaved = vi.fn();
    render(<Settings mode="panel" onSaved={onSaved} onClose={vi.fn()} />);
    await waitFor(() => expect(getActiveModelMock).toHaveBeenCalled());

    await user.type(screen.getByTestId("settings-key-input"), "sk-ant-good");
    await user.click(screen.getByTestId("settings-save-button"));

    await waitFor(() => expect(onSaved).toHaveBeenCalledTimes(1));
    expect(lastSave()).toMatchObject({ provider: "anthropic", model: "remembered-here" });
  });

  /**
   * Typing over a field that could not be read is a decision, not an
   * accident: it is written, and the note about leaving it alone goes.
   */
  it("still saves a model the user typed after its read failed", async () => {
    getActiveModelMock.mockRejectedValue("locked");
    const user = userEvent.setup();
    const onSaved = vi.fn();
    render(<Settings mode="panel" onSaved={onSaved} onClose={vi.fn()} />);
    await screen.findByTestId("settings-model-unread");

    await user.clear(screen.getByTestId("settings-model-input"));
    await user.type(screen.getByTestId("settings-model-input"), "my-model");
    expect(screen.queryByTestId("settings-model-unread")).toBeNull();
    await user.type(screen.getByTestId("settings-key-input"), "sk-ant-good");
    await user.click(screen.getByTestId("settings-save-button"));

    await waitFor(() => expect(onSaved).toHaveBeenCalledTimes(1));
    expect(lastSave()).toMatchObject({ provider: "anthropic", model: "my-model" });
  });

  /** Another provider's model is not this one's, and neither is its read. */
  it("does not carry a model read across a provider switch before the new one is read", async () => {
    getActiveModelMock.mockImplementation((p: string) =>
      p === "anthropic"
        ? Promise.resolve("claude-opus-5")
        : new Promise(() => undefined),
    );
    const user = userEvent.setup();
    const onSaved = vi.fn();
    render(<Settings mode="panel" onSaved={onSaved} onClose={vi.fn()} />);
    await waitFor(() =>
      expect(screen.getByTestId("settings-model-input")).toHaveValue("claude-opus-5"),
    );

    await user.click(screen.getByTestId("settings-provider-groq"));
    await user.type(screen.getByTestId("settings-key-input"), "gsk_good");
    await user.click(screen.getByTestId("settings-save-button"));

    await waitFor(() => expect(onSaved).toHaveBeenCalledTimes(1));
    expect(lastSave().model).toBeUndefined();
  });

  // ---- Where a save landed (#497) ---------------------------------------
  //
  // The save answers, once, where its values went.
  // A save that fell back to the kernel keyring (the Secret Service went
  // away after launch) lasts until the next reboot, and the form says so
  // where the person pressed Save, in the words of the launch banner.

  const DURABLE = { persistent: true, reason: null };
  const FELL_BACK = { persistent: false, reason: "the Secret Service went away" };
  /** The launch banner's text for a keychain that is not durable. */
  const BANNER = keychainNotice(null, FELL_BACK)!.message;

  /** Type a key and press Save. */
  async function saveWithKey(user: ReturnType<typeof userEvent.setup>) {
    await user.type(screen.getByTestId("settings-key-input"), "sk-ant-good");
    await user.click(screen.getByTestId("settings-save-button"));
  }

  it("shows nothing new after a save that went to the durable store", async () => {
    saveProviderSettingsMock.mockResolvedValue(DURABLE);
    const onSaved = vi.fn();
    const user = userEvent.setup();
    render(<Settings mode="blocking" onSaved={onSaved} />);
    await user.type(screen.getByTestId("settings-base-url-input"), "http://x/v1");
    window.localStorage.setItem("edytlab.model.anthropic", "claude-opus-5");

    await saveWithKey(user);

    await waitFor(() => expect(onSaved).toHaveBeenCalledTimes(1));
    expect(screen.queryByTestId("settings-save-session-only")).toBeNull();
    expect(screen.queryByTestId("settings-continue-button")).toBeNull();
  });

  it("says so after a save that fell back, and waits for Continue", async () => {
    saveProviderSettingsMock.mockResolvedValue(FELL_BACK);
    const onSaved = vi.fn();
    const user = userEvent.setup();
    render(<Settings mode="blocking" onSaved={onSaved} />);

    await saveWithKey(user);

    const note = await screen.findByTestId("settings-save-session-only");
    expect(note).toHaveTextContent(BANNER);
    expect(note).toHaveTextContent("the Secret Service went away");
    // The dialog stays up: closing it on `onSaved` would remove the note
    // in the same breath, and the person would never see it.
    expect(onSaved).not.toHaveBeenCalled();
    expect(screen.queryByTestId("settings-save-button")).toBeNull();

    await user.click(screen.getByTestId("settings-continue-button"));
    expect(onSaved).toHaveBeenCalledTimes(1);
  });

  /**
   * One call, one answer: whichever field fell back, the backend says so
   * once, for the whole save, and every field went in that one call.
   */
  it("says so once for a save of the key, base URL, level and model that fell back", async () => {
    window.localStorage.setItem("edytlab.model.anthropic", "claude-opus-5");
    saveProviderSettingsMock.mockResolvedValue(FELL_BACK);
    const onSaved = vi.fn();
    const user = userEvent.setup();
    render(<Settings mode="panel" onSaved={onSaved} onClose={vi.fn()} />);
    await waitFor(() => expect(getEffortForMock).toHaveBeenCalled());
    await user.type(screen.getByTestId("settings-base-url-input"), "http://x/v1");
    await user.selectOptions(screen.getByTestId("settings-effort-select"), "high");

    await saveWithKey(user);

    expect(await screen.findByTestId("settings-save-session-only")).toHaveTextContent(
      BANNER,
    );
    expect(onSaved).not.toHaveBeenCalled();
    expect(saveProviderSettingsMock).toHaveBeenCalledTimes(1);
    expect(lastSave()).toMatchObject({
      provider: "anthropic",
      key: "sk-ant-good",
      baseUrl: "http://x/v1",
      effort: "high",
      model: "claude-opus-5",
    });
  });

  it("says so for a provider that needs no key", async () => {
    window.localStorage.setItem(PROVIDER_STORAGE_KEY, "ollama");
    saveProviderSettingsMock.mockResolvedValue(FELL_BACK);
    const onSaved = vi.fn();
    const user = userEvent.setup();
    render(<Settings mode="blocking" onSaved={onSaved} />);

    await user.click(await screen.findByTestId("settings-save-button"));

    expect(await screen.findByTestId("settings-save-session-only")).toHaveTextContent(
      BANNER,
    );
    expect(onSaved).not.toHaveBeenCalled();
  });

  /**
   * The save happened, so closing the panel is the same as continuing:
   * the app has to hear that it was saved, or it keeps the errors the save
   * has just cleared.
   */
  it("treats Close after a save that fell back as Continue", async () => {
    saveProviderSettingsMock.mockResolvedValue(FELL_BACK);
    const onSaved = vi.fn();
    const onClose = vi.fn();
    const user = userEvent.setup();
    render(<Settings mode="panel" onSaved={onSaved} onClose={onClose} />);
    await saveWithKey(user);
    await screen.findByTestId("settings-save-session-only");

    await user.click(screen.getByTestId("settings-close"));

    expect(onSaved).toHaveBeenCalledTimes(1);
    expect(onClose).not.toHaveBeenCalled();
  });

  it("goes back to Save when another provider is picked", async () => {
    saveProviderSettingsMock.mockResolvedValue(FELL_BACK);
    const user = userEvent.setup();
    render(<Settings mode="panel" onSaved={vi.fn()} onClose={vi.fn()} />);
    await saveWithKey(user);
    await screen.findByTestId("settings-save-session-only");

    await user.click(screen.getByTestId("settings-provider-groq"));

    await waitFor(() =>
      expect(screen.queryByTestId("settings-save-session-only")).toBeNull(),
    );
    expect(screen.getByTestId("settings-save-button")).toBeInTheDocument();
  });

  /** A save that fails is an error, as before, and not a notice. */
  it("shows the error and no notice when the save itself fails", async () => {
    saveProviderSettingsMock.mockRejectedValue("the store is gone");
    const onSaved = vi.fn();
    const user = userEvent.setup();
    render(<Settings mode="blocking" onSaved={onSaved} />);

    await saveWithKey(user);

    expect(await screen.findByTestId("settings-save-error")).toHaveTextContent(
      "the store is gone",
    );
    expect(screen.queryByTestId("settings-save-session-only")).toBeNull();
    expect(onSaved).not.toHaveBeenCalled();
  });
});

describe("Settings as a modal dialog (#1459)", () => {
  it("closes on Escape as a panel, and not as the first-run screen", () => {
    getActiveProviderMock.mockReturnValue(new Promise(() => undefined));
    getActiveModelMock.mockReturnValue(new Promise(() => undefined));
    getBaseUrlForMock.mockReturnValue(new Promise(() => undefined));
    defaultBaseUrlForMock.mockReturnValue(new Promise(() => undefined));
    getEffortForMock.mockReturnValue(new Promise(() => undefined));
    listModelsForMock.mockReturnValue(new Promise(() => undefined));
    mlRuntimeStatusMock.mockReturnValue(new Promise(() => undefined));
    const onClose = vi.fn();

    const first = render(<Settings mode="blocking" onSaved={vi.fn()} onClose={onClose} />);
    fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    expect(onClose).not.toHaveBeenCalled();
    first.unmount();

    render(<Settings mode="panel" onSaved={vi.fn()} onClose={onClose} />);
    fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("keeps Tab inside, with the providers as one stop", async () => {
    const user = userEvent.setup();
    render(
      <>
        <button type="button">behind</button>
        <Settings mode="panel" onSaved={vi.fn()} onClose={vi.fn()} />
      </>,
    );
    const dialog = screen.getByRole("dialog", { name: "Settings" });
    const stops = new Set<Element>();
    for (let i = 0; i < 30; i += 1) {
      await user.tab();
      expect(dialog).toContainElement(document.activeElement as HTMLElement);
      stops.add(document.activeElement!);
    }
    expect([...stops].filter((el) => (el as HTMLInputElement).type === "radio")).toHaveLength(1);
  });
});
