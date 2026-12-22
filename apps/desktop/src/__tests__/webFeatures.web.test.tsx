/**
 * What each build offers: in the browser build, Settings and the header leave out what the hosted
 * server does not offer (ADR 0013 §8, #1190): the ChatGPT and Ollama
 * providers, the Audio (recording latency) and Plugins tabs, the ML runtime
 * line and model rows (one line says the server provides the models), crash
 * reports, and Record, punch-in and the timer. `webFeatures.desktop.test.tsx`
 * checks the desktop still shows every one.
 */

import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";

vi.mock("../lib/transport", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../lib/transport")>()),
  transportKind: "http",
}));
vi.mock("../lib/tauri-bridge", async () => {
  const { crashReportsRow, restingAccount, speechRow } = await import("./settingsBridge");
  return {
    ...restingAccount(),
    ...speechRow(),
    ...crashReportsRow(),
    mlRuntimeStatus: vi.fn().mockResolvedValue({ state: "missing", searched: [] }),
    saveProviderSettings: vi.fn().mockResolvedValue({ persistent: true, reason: null }),
    // A stored address the old screen would have read and sent back.
    getBaseUrlFor: vi.fn().mockResolvedValue("https://gateway.example/v1"),
    testApiKeyFor: vi.fn().mockResolvedValue({
      toolsOk: true,
      modelUnavailable: false,
      model: "m",
      detail: null,
    }),
  };
});

import { AppHeader } from "../components/AppHeader";
import {
  getBaseUrlFor,
  saveProviderSettings,
  testApiKeyFor,
} from "../lib/tauri-bridge";
import { Settings } from "../components/Settings";

function renderHeader() {
  render(
    <AppHeader
      leftView="timeline"
      onSelectView={vi.fn()}
      onOpen={vi.fn()}
      onSettings={vi.fn()}
      isRecording={false}
      onRecord={vi.fn()}
      onTimerRecord={vi.fn()}
      hasProject
    />,
  );
}

describe("the browser build", () => {
  it("offers neither the ChatGPT plan nor Ollama as a provider", async () => {
    render(<Settings mode="panel" onSaved={vi.fn()} onClose={vi.fn()} />);
    await screen.findByTestId("settings-provider-picker");
    expect(screen.getByRole("radio", { name: /Anthropic/ })).toBeInTheDocument();
    expect(screen.queryByLabelText(/Ollama/)).toBeNull();
    expect(screen.queryByLabelText(/ChatGPT/)).toBeNull();
  });

  it("offers exactly the providers the hosted server accepts", async () => {
    render(<Settings mode="panel" onSaved={vi.fn()} onClose={vi.fn()} />);
    await screen.findByTestId("settings-provider-picker");
    const names = screen.getAllByRole("radio").map((r) => r.getAttribute("aria-label") ?? r.closest("label")?.textContent ?? "");
    for (const p of ["Anthropic", "OpenRouter", "OpenAI", "Groq", "Gemini"]) {
      expect(names.some((n) => n.includes(p)), p).toBe(true);
    }
    expect(names).toHaveLength(5);
  });

  it("says the key is kept encrypted on the server, not in a keychain (#1283)", async () => {
    render(<Settings mode="blocking" onSaved={vi.fn()} />);
    await screen.findByTestId("settings-provider-picker");
    expect(screen.getByText(/stored encrypted on the server/)).toBeInTheDocument();
    expect(screen.queryByText(/keychain/i)).toBeNull();
    expect(screen.queryByText(/ChatGPT plan/)).toBeNull();
  });

  it("has no Base URL field, reads no address, and Save and Test send none (#1283)", async () => {
    render(<Settings mode="blocking" onSaved={vi.fn()} />);
    await screen.findByTestId("settings-provider-picker");
    // Long enough for the provider's reads to land, even with the
    // scheduler running late: the old screen read the address with them.
    await act(() => new Promise((r) => setTimeout(r, 200)));
    expect(getBaseUrlFor).not.toHaveBeenCalled();
    expect(screen.queryByTestId("settings-base-url-input")).toBeNull();
    expect(screen.queryByText("Base URL")).toBeNull();
    fireEvent.change(screen.getByTestId("settings-key-input"), {
      target: { value: "sk-test-key" },
    });
    fireEvent.click(screen.getByTestId("settings-test-button"));
    await waitFor(() => expect(testApiKeyFor).toHaveBeenCalled());
    expect(vi.mocked(testApiKeyFor).mock.calls[0][2]).toBeUndefined();
    fireEvent.click(screen.getByTestId("settings-save-button"));
    await waitFor(() => expect(saveProviderSettings).toHaveBeenCalled());
    expect(vi.mocked(saveProviderSettings).mock.calls[0][0].baseUrl).toBeUndefined();
    expect(getBaseUrlFor).not.toHaveBeenCalled();
  });

  it("has no Audio or Plugins tab", async () => {
    render(<Settings mode="panel" onSaved={vi.fn()} onClose={vi.fn()} />);
    await screen.findByTestId("settings-tab-account");
    expect(screen.queryByTestId("settings-tab-audio")).toBeNull();
    expect(screen.queryByTestId("settings-tab-plugins")).toBeNull();
  });

  it("says the server provides the models, with no runtime line, model rows or crash reports", async () => {
    render(<Settings mode="panel" onSaved={vi.fn()} onClose={vi.fn()} />);
    expect(await screen.findByTestId("models-provided-by-server")).toHaveTextContent(
      "provided by the server",
    );
    expect(screen.queryByTestId("settings-ml-runtime")).toBeNull();
    expect(screen.queryByRole("button", { name: /Download/ })).toBeNull();
    expect(screen.queryByText(/crash reports/i)).toBeNull();
  });

  it("has no Record, punch-in or timer in the header", () => {
    renderHeader();
    expect(screen.queryByTestId("record-btn")).toBeNull();
    expect(screen.queryByText(/Record/)).toBeNull();
    expect(screen.getByTestId("open-settings-button")).toBeInTheDocument();
  });
});
