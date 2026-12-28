/**
 * What each build offers: on the desktop, everything the browser build hides (#1190) is still
 * there. `webFeatures.web.test.tsx` checks the browser side.
 */

import { render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";

vi.mock("../lib/tauri-bridge", async () => {
  const { crashReportsRow, restingAccount, speechRow } = await import("./settingsBridge");
  return {
    ...restingAccount(),
    ...speechRow(),
    ...crashReportsRow(),
    mlRuntimeStatus: vi.fn().mockResolvedValue({ state: "missing", searched: [] }),
  };
});

import { AppHeader } from "../components/AppHeader";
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

describe("the desktop build", () => {
  it("offers the ChatGPT plan and Ollama", async () => {
    render(<Settings mode="panel" onSaved={vi.fn()} onClose={vi.fn()} />);
    await screen.findByTestId("settings-provider-picker");
    expect(screen.getByLabelText(/Ollama/)).toBeInTheDocument();
    expect(screen.getByLabelText(/ChatGPT/)).toBeInTheDocument();
  });

  it("keeps the keychain wording and the Base URL field", async () => {
    render(<Settings mode="blocking" onSaved={vi.fn()} />);
    await screen.findByTestId("settings-provider-picker");
    expect(screen.getByText(/stored in your OS\s+keychain/)).toBeInTheDocument();
    expect(screen.getByTestId("settings-base-url-input")).toBeInTheDocument();
  });

  it("has the Audio and Plugins tabs", async () => {
    render(<Settings mode="panel" onSaved={vi.fn()} onClose={vi.fn()} />);
    expect(await screen.findByTestId("settings-tab-audio")).toBeInTheDocument();
    expect(screen.getByTestId("settings-tab-plugins")).toBeInTheDocument();
  });

  it("shows the runtime line and the model rows, not the server line", async () => {
    render(<Settings mode="panel" onSaved={vi.fn()} onClose={vi.fn()} />);
    expect(await screen.findByTestId("settings-ml-runtime")).toBeInTheDocument();
    expect(screen.queryByTestId("models-provided-by-server")).toBeNull();
  });

  it("has Record in the header", () => {
    renderHeader();
    expect(screen.getByTestId("record-btn")).toBeInTheDocument();
  });
});
