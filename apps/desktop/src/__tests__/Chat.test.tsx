/**
 * Chat — basic rendering, input handling, and bridge integration.
 *
 * The bridge is mocked so we can assert that submitting the form calls
 * `sendMessage` with the typed text, and so the agent event listeners
 * can be driven directly from the test.
 */

import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";

import type { ToolView } from "../lib/tauri-bridge";

const cbs = {
  textDelta: [] as ((text: string) => void)[],
  toolCall: [] as ((name: string, id: string) => void)[],
  toolCallEnd: [] as ((id: string, ok: boolean, view?: ToolView) => void)[],
  nodeCreated: [] as ((nodeId: string) => void)[],
  done: [] as (() => void)[],
  plan: [] as ((steps: Record<string, unknown>[]) => void)[],
  planUnavailable: [] as ((reason: string) => void)[],
};

const sendMessageMock = vi.fn();
const stopChatTurnMock = vi.fn();
const getActiveProviderMock = vi.fn();
const getActiveModelMock = vi.fn();
const setActiveModelMock = vi.fn();

vi.mock("../lib/tauri-bridge", () => ({
  sendMessage: (text: string) => sendMessageMock(text),
  stopChatTurn: () => stopChatTurnMock(),
  getActiveProvider: () => getActiveProviderMock(),
  getActiveModel: (provider: string) => getActiveModelMock(provider),
  setActiveModel: (provider: string, model: string) =>
    setActiveModelMock(provider, model),
  approvePlan: vi.fn(() => Promise.resolve()),
  rejectPlan: vi.fn(() => Promise.resolve()),
  getPlanFirst: vi.fn(() => Promise.resolve(false)),
  setPlanFirst: vi.fn(() => Promise.resolve()),
  listCapabilities: vi.fn(() =>
    Promise.resolve({
      tools: [
        {
          name: "render_preview",
          description: "Preview the rendered audio.",
          category: "session",
        },
      ],
      skills: [],
      agents: [],
      mcp_servers: [],
    }),
  ),
  onTextDelta: vi.fn((cb: (t: string) => void) => {
    cbs.textDelta.push(cb);
    return Promise.resolve(() => undefined);
  }),
  onToolCall: vi.fn((cb: (n: string, i: string) => void) => {
    cbs.toolCall.push(cb);
    return Promise.resolve(() => undefined);
  }),
  onToolCallEnd: vi.fn(
    (cb: (id: string, ok: boolean, view?: ToolView) => void) => {
      cbs.toolCallEnd.push(cb);
      return Promise.resolve(() => undefined);
    },
  ),
  onNodeCreated: vi.fn((cb: (n: string) => void) => {
    cbs.nodeCreated.push(cb);
    return Promise.resolve(() => undefined);
  }),
  onAgentDone: vi.fn((cb: () => void) => {
    cbs.done.push(cb);
    return Promise.resolve(() => undefined);
  }),
  onPlan: vi.fn((cb: (steps: Record<string, unknown>[]) => void) => {
    cbs.plan.push(cb);
    return Promise.resolve(() => undefined);
  }),
  onPlanUnavailable: vi.fn((cb: (reason: string) => void) => {
    cbs.planUnavailable.push(cb);
    return Promise.resolve(() => undefined);
  }),
  onPlanRejected: vi.fn(() => Promise.resolve(() => undefined)),
}));

import { CUT_OFF_NOTE, Chat, RETRY_CONTINUE_TEXT, wireTime } from "../components/Chat";
import { COMMANDS } from "../components/CommandPalette";
import { RELOADED_FOR_RESTART_AT, TURN_IN_FLIGHT, setTabPerson } from "../lib/restartRecovery";
import { MODEL_STORAGE_KEY_PREFIX } from "../lib/model-storage";

const flush = () => new Promise<void>((r) => setTimeout(r, 0));

describe("Chat", () => {
  beforeEach(() => {
    sendMessageMock.mockReset();
    sendMessageMock.mockResolvedValue(undefined);
    stopChatTurnMock.mockReset();
    getActiveProviderMock.mockReset().mockResolvedValue("anthropic");
    getActiveModelMock.mockReset().mockResolvedValue("");
    setActiveModelMock.mockReset().mockResolvedValue(undefined);
    window.localStorage.clear();
    cbs.textDelta = [];
    cbs.toolCall = [];
    cbs.toolCallEnd = [];
    cbs.nodeCreated = [];
    cbs.done = [];
    cbs.plan = [];
    cbs.planUnavailable = [];
  });

  it("renders the input, send button, and Render Preview button", () => {
    render(<Chat />);
    expect(screen.getByLabelText("Message")).toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: /send/i }),
    ).toBeInTheDocument();
    expect(screen.getByTestId("render-preview-button")).toBeInTheDocument();
  });

  it("sends a typed message via the bridge and shows it in the log", async () => {
    const user = userEvent.setup();
    render(<Chat />);
    await act(async () => {
      await flush();
    });

    const input = screen.getByLabelText("Message");
    await user.type(input, "normalize to -1 dBFS");
    await user.click(screen.getByRole("button", { name: /send/i }));

    expect(sendMessageMock).toHaveBeenCalledWith("normalize to -1 dBFS");
    const bubbles = screen.getAllByTestId("message-bubble");
    expect(bubbles.some((b) => b.dataset.role === "user")).toBe(true);
    expect(bubbles[bubbles.length - 1].textContent).toContain(
      "normalize to -1 dBFS",
    );
  });

  it("offers Stop while a reply runs, and stops it once (#1454)", async () => {
    let endTurn: () => void = () => undefined;
    sendMessageMock.mockReturnValue(
      new Promise<void>((resolve) => {
        endTurn = resolve;
      }),
    );
    stopChatTurnMock.mockImplementation(() => {
      // The backend ends the turn: the reply so far is done, and the send
      // resolves.
      act(() => {
        cbs.done.forEach((cb) => cb());
        endTurn();
      });
      return Promise.resolve(true);
    });
    const user = userEvent.setup();
    render(<Chat />);
    await act(async () => {
      await flush();
    });

    await user.type(screen.getByLabelText("Message"), "raise the gain");
    await user.click(screen.getByRole("button", { name: /send/i }));
    const stop = await screen.findByRole("button", { name: "Stop the reply" });
    await user.dblClick(stop);

    await screen.findByTestId("chat-stopped");
    expect(stopChatTurnMock).toHaveBeenCalledTimes(1);
    expect(screen.queryByTestId("chat-stop")).toBeNull();
    expect(screen.getByRole("button", { name: /send/i })).toBeInTheDocument();
    expect(screen.queryByTestId("chat-error")).toBeNull();
  });

  it("offers no Retry for a Stop that failed, which would send the message again (#1454)", async () => {
    sendMessageMock.mockReturnValue(new Promise<void>(() => undefined));
    stopChatTurnMock.mockRejectedValue("the agent is not responding");
    const user = userEvent.setup();
    render(<Chat />);
    await act(async () => {
      await flush();
    });

    await user.type(screen.getByLabelText("Message"), "raise the gain");
    await user.click(screen.getByRole("button", { name: /send/i }));
    await user.click(await screen.findByRole("button", { name: "Stop the reply" }));
    expect(await screen.findByTestId("chat-error")).toHaveTextContent("Could not stop");
    expect(screen.queryByRole("button", { name: "Retry" })).toBeNull();
    expect(sendMessageMock).toHaveBeenCalledTimes(1);
  });

  it("leaves no Stopped note when the reply ends by itself as Stop is pressed", async () => {
    let endTurn: () => void = () => undefined;
    sendMessageMock.mockReturnValue(
      new Promise<void>((resolve) => {
        endTurn = resolve;
      }),
    );
    let answerStop: (stopped: boolean) => void = () => undefined;
    stopChatTurnMock.mockReturnValue(
      new Promise<boolean>((resolve) => {
        answerStop = resolve;
      }),
    );
    const user = userEvent.setup();
    render(<Chat />);
    await act(async () => {
      await flush();
    });

    await user.type(screen.getByLabelText("Message"), "raise the gain");
    await user.click(screen.getByRole("button", { name: /send/i }));
    await user.click(await screen.findByRole("button", { name: "Stop the reply" }));
    // The turn finishes first; then the Stop finds nothing to stop.
    await act(async () => {
      endTurn();
      await flush();
    });
    await act(async () => {
      answerStop(false);
      await flush();
    });
    await waitFor(() =>
      expect(screen.queryByRole("button", { name: "Stop the reply" })).toBeNull(),
    );
    expect(screen.queryByTestId("chat-stopped")).toBeNull();
  });

  it("leaves no Stopped note when no turn was running to stop", async () => {
    let endTurn: () => void = () => undefined;
    sendMessageMock.mockReturnValue(
      new Promise<void>((resolve) => {
        endTurn = resolve;
      }),
    );
    stopChatTurnMock.mockResolvedValue(false);
    const user = userEvent.setup();
    render(<Chat />);
    await act(async () => {
      await flush();
    });

    await user.type(screen.getByLabelText("Message"), "raise the gain");
    await user.click(screen.getByRole("button", { name: /send/i }));
    await user.click(await screen.findByRole("button", { name: "Stop the reply" }));
    // Pressable again: nothing was stopped.
    await waitFor(() =>
      expect(screen.getByRole("button", { name: "Stop the reply" })).toBeEnabled(),
    );
    await act(async () => {
      endTurn();
      await flush();
    });
    expect(screen.queryByTestId("chat-stopped")).toBeNull();
  });

  it("renders streamed assistant deltas and a running tool badge", async () => {
    render(<Chat />);
    await act(async () => {
      await flush();
    });

    await act(async () => {
      cbs.textDelta[0]("loaded foo.wav");
      cbs.toolCall[0]("normalize", "tool-1");
    });

    expect(screen.getByText(/loaded foo\.wav/)).toBeInTheDocument();
    const badge = screen.getByTestId("tool-badge");
    expect(badge).toHaveAttribute("data-status", "running");
  });

  /**
   * The speech-setup card (#384).
   *
   * The card used to be found by searching the assistant's reply for the
   * words of the backend's error, a coupling the compiler cannot see: the
   * assistant rephrases the error, and a reply about anything else can
   * contain the words. It is drawn from the failed call's own view now (the
   * backend turns the marker that begins `transcribe`'s error into a
   * `model_setup` view), under that call's badge, so these tests send a view
   * and never any of the tool's words.
   */
  describe("the speech-setup card", () => {
    const PROBLEMS = [
      "model_not_downloaded",
      "runtime_unavailable",
      "model_damaged",
      "model_path_invalid",
    ] as const;

    async function failedTranscribe(
      view: ToolView | undefined,
      onOpenSettings?: () => void,
    ) {
      render(<Chat onOpenSettings={onOpenSettings} />);
      await act(async () => {
        await flush();
      });
      await act(async () => {
        cbs.toolCall[0]("transcribe", "t1");
      });
      await act(async () => {
        cbs.toolCallEnd[0]("t1", false, view);
      });
    }

    for (const problem of PROBLEMS) {
      it(`appears under the call for ${problem}`, async () => {
        await failedTranscribe({ type: "model_setup", model: "speech", problem });
        const card = screen.getByTestId("model-setup-card");
        expect(card).toHaveAttribute("data-problem", problem);
        // It is under that call's badge, not in a message of its own.
        expect(card.previousElementSibling).toBe(screen.getByTestId("tool-badge"));
        expect(screen.queryByTestId("message-bubble")).toBeNull();
      });
    }

    it("sends the user to Settings to download the model, and says nothing to install", async () => {
      const onOpenSettings = vi.fn();
      await failedTranscribe(
        { type: "model_setup", model: "speech", problem: "model_not_downloaded" },
        onOpenSettings,
      );
      const card = screen.getByTestId("model-setup-card");
      expect(card.textContent).toContain("Settings → Account");
      expect(card.textContent).toContain("Download");
      expect(card.textContent).not.toMatch(/fetch-models|install/i);
      await userEvent.click(screen.getByTestId("model-setup-open-settings"));
      expect(onOpenSettings).toHaveBeenCalledTimes(1);
      // It says which row to show: Account is a tall tab and the row is last.
      expect(onOpenSettings).toHaveBeenCalledWith("speech-model");
    });

    it("sends a damaged model to Remove and Download again", async () => {
      const onOpenSettings = vi.fn();
      await failedTranscribe({ type: "model_setup", model: "speech", problem: "model_damaged" }, onOpenSettings);
      const card = screen.getByTestId("model-setup-card");
      expect(card.textContent).toContain("Remove");
      expect(card.textContent).toContain("Download it again");
      await userEvent.click(screen.getByTestId("model-setup-open-settings"));
      expect(onOpenSettings).toHaveBeenCalledTimes(1);
    });

    it("names ORT_DYLIB_PATH for a build with no runtime, with no Settings button: Settings cannot fix it", async () => {
      await failedTranscribe({ type: "model_setup", model: "speech", problem: "runtime_unavailable" }, vi.fn());
      const card = screen.getByTestId("model-setup-card");
      expect(card.textContent).toContain("ORT_DYLIB_PATH");
      expect(screen.queryByTestId("model-setup-open-settings")).toBeNull();
    });

    it("names WHISPER_MODEL_PATH for a wrong folder, with no Settings button", async () => {
      await failedTranscribe({ type: "model_setup", model: "speech", problem: "model_path_invalid" }, vi.fn());
      const card = screen.getByTestId("model-setup-card");
      expect(card.textContent).toContain("WHISPER_MODEL_PATH");
      expect(screen.queryByTestId("model-setup-open-settings")).toBeNull();
    });

    it("has no button when there is no Settings to open", async () => {
      await failedTranscribe({ type: "model_setup", model: "speech", problem: "model_not_downloaded" });
      expect(screen.getByTestId("model-setup-card")).toBeInTheDocument();
      expect(screen.queryByTestId("model-setup-open-settings")).toBeNull();
    });

    it("does not appear for a transcribe that failed for any other reason", async () => {
      await failedTranscribe(undefined);
      expect(screen.queryByTestId("model-setup-card")).toBeNull();
      expect(screen.getByTestId("tool-badge")).toHaveAttribute("data-status", "error");
    });

    /**
     * What used to raise the card: the assistant's words. They are text now,
     * whatever they say.
     */
    it("never appears for what the assistant writes", async () => {
      render(<Chat />);
      await act(async () => {
        await flush();
      });
      const THINGS_THE_OLD_CARD_MATCHED = [
        "Could not complete request: speech-to-text is not implemented in this build",
        "Whisper model not found at /models/x.onnx",
        "set WHISPER_MODEL_PATH to an ONNX Whisper export",
        "The speech model is not downloaded. Open Settings → Account and press Download.",
      ];
      for (const text of THINGS_THE_OLD_CARD_MATCHED) {
        await act(async () => {
          cbs.textDelta[0](text);
          cbs.done.forEach((cb) => cb());
        });
      }
      expect(screen.queryByTestId("model-setup-card")).toBeNull();
      expect(screen.queryByTestId("whisper-unavailable-card")).toBeNull();
      expect(screen.getAllByTestId("message-bubble").length).toBeGreaterThan(0);
    });

    it("stays away for an ordinary assistant message", async () => {
      render(<Chat />);
      await act(async () => {
        await flush();
      });
      await act(async () => {
        cbs.textDelta[0]("normalized track 1 to -1 dBFS");
        cbs.done.forEach((cb) => cb());
      });
      expect(screen.queryByTestId("model-setup-card")).toBeNull();
    });
  });

  /**
   * The speaker and stem models' cards (#1398): `diarize` and
   * `separate_stems` answer the same four setup problems with markers of
   * their own, and the backend sends the same view with their `model`. Each
   * card names its own model and row, never the speech model's.
   */
  describe("the speaker and stem setup cards", () => {
    const CASES = [
      {
        tool: "diarize",
        model: "speaker",
        row: "speaker-model",
        name: "speaker model",
        row_label: "Speaker model",
        size: "33 MB",
        variable: "DIARIZE_MODEL_PATH",
      },
      {
        tool: "separate_stems",
        model: "stem",
        row: "stem-model",
        name: "stem model",
        row_label: "Stem model",
        size: "171 MB",
        variable: "DEMUCS_MODEL_PATH",
      },
    ] as const;

    async function failed(tool: string, view: ToolView | undefined, onOpenSettings?: () => void) {
      render(<Chat onOpenSettings={onOpenSettings} />);
      await act(async () => {
        await flush();
      });
      await act(async () => {
        cbs.toolCall[0](tool, "t1");
      });
      await act(async () => {
        cbs.toolCallEnd[0]("t1", false, view);
      });
    }

    for (const c of CASES) {
      it(`sends a missing ${c.name} to Download on its own row`, async () => {
        const onOpenSettings = vi.fn();
        await failed(
          c.tool,
          { type: "model_setup", model: c.model, problem: "model_not_downloaded" },
          onOpenSettings,
        );
        const card = screen.getByTestId("model-setup-card");
        expect(card).toHaveAttribute("data-model", c.model);
        expect(card.previousElementSibling).toBe(screen.getByTestId("tool-badge"));
        expect(card.textContent).toContain(`The ${c.name} is not downloaded`);
        expect(card.textContent).toContain(`Download beside ${c.row_label}`);
        expect(card.textContent).toContain(c.size);
        expect(card.textContent).not.toMatch(/speech|transcri|install/i);
        await userEvent.click(screen.getByTestId("model-setup-open-settings"));
        expect(onOpenSettings).toHaveBeenCalledWith(c.row);
      });

      it(`sends a damaged ${c.name} to Remove and Download again`, async () => {
        const onOpenSettings = vi.fn();
        await failed(
          c.tool,
          { type: "model_setup", model: c.model, problem: "model_damaged" },
          onOpenSettings,
        );
        const card = screen.getByTestId("model-setup-card");
        expect(card.textContent).toContain(`Remove beside ${c.row_label}`);
        expect(card.textContent).toContain("Download it again");
        await userEvent.click(screen.getByTestId("model-setup-open-settings"));
        expect(onOpenSettings).toHaveBeenCalledWith(c.row);
      });

      it(`names ${c.variable} for a wrong folder, without a Settings button`, async () => {
        await failed(
          c.tool,
          { type: "model_setup", model: c.model, problem: "model_path_invalid" },
          vi.fn(),
        );
        expect(screen.getByTestId("model-setup-card").textContent).toContain(c.variable);
        expect(screen.queryByTestId("model-setup-open-settings")).toBeNull();
      });

      it(`names ORT_DYLIB_PATH for ${c.tool} with no runtime, without a Settings button`, async () => {
        await failed(
          c.tool,
          { type: "model_setup", model: c.model, problem: "runtime_unavailable" },
          vi.fn(),
        );
        const card = screen.getByTestId("model-setup-card");
        expect(card.textContent).toContain("ORT_DYLIB_PATH");
        expect(card.textContent).not.toMatch(/transcri/i);
        expect(screen.queryByTestId("model-setup-open-settings")).toBeNull();
      });
    }

    it("draws no card for a diarize that failed for any other reason", async () => {
      await failed("diarize", undefined);
      expect(screen.queryByTestId("model-setup-card")).toBeNull();
      expect(screen.getByTestId("tool-badge")).toHaveAttribute("data-status", "error");
    });
  });

  /**
   * `plot_spectrum` computed a curve, the backend threw it away, and the
   * chart component sat in the tree with no call site — the whole
   * feature was unreachable from the app. This drives the same event the
   * real bridge does.
   */
  it("draws the spectrum chart when a tool call returns one", async () => {
    render(<Chat />);
    await act(async () => {
      await flush();
    });

    await act(async () => {
      cbs.toolCall[0]("plot_spectrum", "tool-1");
      cbs.toolCallEnd[0]("tool-1", true, {
        type: "spectrum",
        points: [
          { hz: 0, db: -120 },
          { hz: 440, db: -6 },
          { hz: 8000, db: -80 },
        ],
        // plot_spectrum's own wording, capital and all.
        summary: "Track 0 0.00\u20130.50s: peak 440 Hz at -6.0 dBFS, centroid 1.2 kHz.",
      });
    });

    expect(
      screen.getByTestId("spectrum-chart"),
      "the tool returned a spectrum and nothing was drawn",
    ).toBeInTheDocument();
    expect(screen.getByTestId("spectrum-caption")).toHaveTextContent(
      /^Track 1 0\.00/,
    );
    // The canvas is opaque to assistive tech unless we say what's in it.
    expect(screen.getByRole("img")).toHaveAttribute(
      "aria-label",
      expect.stringContaining("440"),
    );
  });

  it("leaves the badge alone for tools that return no chart", async () => {
    render(<Chat />);
    await act(async () => {
      await flush();
    });

    await act(async () => {
      cbs.toolCall[0]("normalize", "tool-1");
      cbs.toolCallEnd[0]("tool-1", true);
    });

    expect(screen.getByTestId("tool-badge")).toHaveAttribute(
      "data-status",
      "ok",
    );
    expect(screen.queryByTestId("spectrum-chart")).not.toBeInTheDocument();
  });

  /**
   * Two tool calls in flight at once must not cross their results — the
   * chart hangs off the id, same as the badge status does.
   */
  it("attaches the chart to the call that produced it", async () => {
    render(<Chat />);
    await act(async () => {
      await flush();
    });

    await act(async () => {
      cbs.toolCall[0]("normalize", "tool-1");
      cbs.toolCall[0]("plot_spectrum", "tool-2");
      cbs.toolCallEnd[0]("tool-2", true, {
        type: "spectrum",
        points: [{ hz: 440, db: -6 }],
        summary: null,
      });
    });

    const charts = screen.getAllByTestId("spectrum-chart");
    expect(charts).toHaveLength(1);
    const badges = screen.getAllByTestId("tool-badge");
    expect(badges[0]).toHaveAttribute("data-status", "running");
    expect(badges[1]).toHaveAttribute("data-status", "ok");
    // The chart belongs to the second badge's row, not the first.
    expect(badges[1].closest("div")?.parentElement).toContainElement(charts[0]);
  });

  it("renders a node-created divider when the agent emits one", async () => {
    render(<Chat />);
    await act(async () => {
      await flush();
    });

    await act(async () => {
      cbs.toolCall[0]("normalize", "tool-1");
      cbs.nodeCreated[0]("a".repeat(64));
    });

    expect(screen.getByTestId("node-divider")).toBeInTheDocument();
  });

  it("surfaces a friendly error if sendMessage rejects", async () => {
    sendMessageMock.mockRejectedValueOnce("source is silent");
    const user = userEvent.setup();
    render(<Chat />);
    await act(async () => {
      await flush();
    });

    const input = screen.getByLabelText("Message");
    await user.type(input, "normalize");
    await user.click(screen.getByRole("button", { name: /send/i }));
    await act(async () => {
      await flush();
    });

    const err = await screen.findByTestId("chat-error");
    expect(err.textContent).toContain("source is silent");
  });

  // A request that fails before the model streams anything produces no
  // agent event to clear "awaiting" (#404), so the pill used to sit beside
  // the error for good.
  it("stops showing the thinking indicator when the send fails", async () => {
    sendMessageMock.mockRejectedValueOnce("the model fell over");
    const user = userEvent.setup();
    render(<Chat />);
    await act(async () => {
      await flush();
    });

    await user.type(screen.getByLabelText("Message"), "make it louder");
    await user.click(screen.getByRole("button", { name: /send/i }));
    await act(async () => {
      await flush();
    });

    expect(await screen.findByTestId("chat-error")).toBeInTheDocument();
    expect(screen.queryByTestId("thinking-indicator")).not.toBeInTheDocument();
  });

  it("shows the thinking indicator again when a failed send is retried", async () => {
    sendMessageMock.mockRejectedValueOnce("the model fell over");
    const user = userEvent.setup();
    render(<Chat />);
    await act(async () => {
      await flush();
    });
    await user.type(screen.getByLabelText("Message"), "make it louder");
    await user.click(screen.getByRole("button", { name: /send/i }));
    await act(async () => {
      await flush();
    });
    await screen.findByTestId("chat-error");

    sendMessageMock.mockReturnValueOnce(new Promise(() => undefined));
    await user.click(screen.getByRole("button", { name: /retry/i }));
    await act(async () => {
      await flush();
    });

    expect(screen.getByTestId("thinking-indicator")).toBeInTheDocument();
    expect(screen.queryByTestId("chat-error")).not.toBeInTheDocument();
  });

  /**
   * A mistyped key got the provider's raw JSON and a Retry that repeats
   * the 401: the way to Settings was offered only for "no agent" (#414,
   * found by a native run against Anthropic with a wrong key). Which
   * messages count is tabled in chatErrors.test.ts; this is the banner.
   */
  describe("the Open Settings button on a failed send", () => {
    const api = (status: number, body: string) =>
      `ai error: the model provider returned an error (${status}): ${body}`;
    const ANTHROPIC_WRONG_KEY = api(
      401,
      '{"type":"error","error":{"type":"authentication_error","message":"invalid x-api-key"}}',
    );

    async function sendAndFail(error: unknown) {
      const onOpenSettings = vi.fn();
      sendMessageMock.mockRejectedValueOnce(error);
      const user = userEvent.setup();
      render(<Chat onOpenSettings={onOpenSettings} />);
      await act(async () => {
        await flush();
      });
      await user.type(screen.getByLabelText("Message"), "make it louder");
      await user.click(screen.getByRole("button", { name: /send/i }));
      const banner = await screen.findByTestId("chat-error");
      return { user, banner, onOpenSettings };
    }

    it("appears when Anthropic rejects the key, says so, and opens Settings", async () => {
      const { user, banner, onOpenSettings } =
        await sendAndFail(ANTHROPIC_WRONG_KEY);

      await user.click(screen.getByTestId("chat-error-open-settings"));
      expect(onOpenSettings).toHaveBeenCalledTimes(1);

      expect(banner).toHaveTextContent(/^The provider rejected the API key\./);
      // The detail stays: the status and the provider's own words.
      expect(banner).toHaveTextContent("(401)");
      expect(banner).toHaveTextContent("invalid x-api-key");
    });

    it("appears when an OpenAI-compatible provider rejects the key", async () => {
      await sendAndFail(
        api(
          401,
          '{"error":{"message":"Incorrect API key provided: sk-abc***xyz.","type":"invalid_request_error","code":"invalid_api_key"}}',
        ),
      );
      expect(
        screen.getByTestId("chat-error-open-settings"),
      ).toBeInTheDocument();
    });

    it("still appears when no agent is configured (#250)", async () => {
      const { banner } = await sendAndFail(
        "No AI provider is set up yet. Add an API key in Settings, or choose Ollama.",
      );
      // No key was sent, so none was rejected.
      expect(banner).toHaveTextContent(/^No AI provider is set up yet/);
      expect(
        screen.getByTestId("chat-error-open-settings"),
      ).toBeInTheDocument();
    });

    it("stays away for a server error, which Retry is for", async () => {
      const { banner } = await sendAndFail(
        api(
          500,
          '{"type":"error","error":{"type":"api_error","message":"Internal server error"}}',
        ),
      );
      expect(banner).toHaveTextContent(/^Could not complete request:/);
      expect(
        screen.queryByTestId("chat-error-open-settings"),
      ).not.toBeInTheDocument();
      expect(screen.getByRole("button", { name: /retry/i })).toBeInTheDocument();
    });

    it("stays away for a rate limit, even one that names the key", async () => {
      await sendAndFail(
        api(
          429,
          '{"error":{"message":"Rate limit reached for this API key. Please try again in 20s.","code":"rate_limit_exceeded"}}',
        ),
      );
      expect(
        screen.queryByTestId("chat-error-open-settings"),
      ).not.toBeInTheDocument();
    });
  });

  it("invokes onRequestRenderPreview when the button is clicked", async () => {
    const onClick = vi.fn();
    const user = userEvent.setup();
    render(<Chat onRequestRenderPreview={onClick} />);
    await user.click(screen.getByTestId("render-preview-button"));
    expect(onClick).toHaveBeenCalledTimes(1);
  });

  it("shows the thinking indicator while awaiting the first delta", async () => {
    const user = userEvent.setup();
    render(<Chat />);
    await act(async () => {
      await flush();
    });

    const input = screen.getByLabelText("Message");
    await user.type(input, "normalize to -1");
    await user.click(screen.getByRole("button", { name: /send/i }));
    await act(async () => {
      await flush();
    });
    expect(screen.getByTestId("thinking-indicator")).toBeInTheDocument();

    await act(async () => {
      cbs.textDelta[0]("ok");
    });
    expect(screen.queryByTestId("thinking-indicator")).not.toBeInTheDocument();
  });

  it("renders action chips on the last assistant message and resubmits on click", async () => {
    const user = userEvent.setup();
    render(<Chat />);
    await act(async () => {
      await flush();
    });

    // Drive an assistant turn that mentions `render_preview`.
    await act(async () => {
      cbs.textDelta[0](
        "Loaded track 0. You can `render_preview` or normalize.",
      );
      cbs.done[0]();
    });

    const chips = screen.getAllByTestId("message-chip");
    expect(chips.length).toBeGreaterThan(0);
    const previewChip = chips.find((c) =>
      c.getAttribute("data-chip-id")?.startsWith("render_preview"),
    );
    expect(previewChip).toBeDefined();

    sendMessageMock.mockReset();
    sendMessageMock.mockResolvedValue(undefined);
    await user.click(previewChip!);
    expect(sendMessageMock).toHaveBeenCalledTimes(1);
    expect(sendMessageMock.mock.calls[0][0]).toMatch(/preview/i);
  });

  it("opens the capabilities menu when the + toggle is clicked", async () => {
    const user = userEvent.setup();
    render(<Chat />);
    await act(async () => {
      await flush();
    });

    expect(screen.queryByTestId("capabilities-menu")).not.toBeInTheDocument();
    await user.click(screen.getByTestId("capabilities-toggle"));
    expect(screen.getByTestId("capabilities-menu")).toBeInTheDocument();
  });
});

/**
 * A model the provider has retired (#468). The person chose it, nothing
 * rewrites the choice, and every message then fails the same way. The banner
 * names the model and offers the provider's default as one explicit click:
 * nothing is switched without it.
 */
/**
 * A turn a server restart cut off (#1377). The send is remembered in the
 * tab's sessionStorage; the page reloads once the server is back, and the
 * message comes back to the box with a note, never sent again by itself.
 */
describe("Chat, after a server restart cut a turn off", () => {
  beforeEach(() => {
    sendMessageMock.mockReset();
    sendMessageMock.mockResolvedValue(undefined);
    window.localStorage.clear();
    window.sessionStorage.clear();
    setTabPerson("person-ana");
  });

  const PROJECT = "projects/tone";
  const turn = (record: object) =>
    window.sessionStorage.setItem(
      TURN_IN_FLIGHT,
      JSON.stringify({ person: "person-ana", project: PROJECT, ...record }),
    );

  it("puts the message back in the box with a note, and sends nothing", async () => {
    turn({ text: "fade the intro", at: 1_000 });
    window.sessionStorage.setItem(RELOADED_FOR_RESTART_AT, "5000");
    render(<Chat project={PROJECT} />);
    await act(async () => {
      await flush();
    });
    expect(screen.getByTestId("chat-cut-off")).toHaveTextContent(CUT_OFF_NOTE);
    expect(screen.getByLabelText("Message")).toHaveValue("fade the intro");
    expect(sendMessageMock).not.toHaveBeenCalled();
    expect(window.sessionStorage.getItem(TURN_IN_FLIGHT)).toBeNull();
  });

  it("waits for the project to reopen, and gives it back only there and only to its sender", async () => {
    turn({ text: "fade the intro", at: 1_000 });
    window.sessionStorage.setItem(RELOADED_FOR_RESTART_AT, "5000");
    const { rerender } = render(<Chat />);
    await act(async () => {
      await flush();
    });
    // Taken as the page loads: nothing is left for a later reload.
    expect(window.sessionStorage.getItem(TURN_IN_FLIGHT)).toBeNull();
    expect(screen.queryByTestId("chat-cut-off")).toBeNull();
    rerender(<Chat project={PROJECT} />);
    await act(async () => {
      await flush();
    });
    expect(screen.getByLabelText("Message")).toHaveValue("fade the intro");
  });

  it("gives nothing back in another project, or to another person", async () => {
    turn({ text: "fade the intro", at: 1_000 });
    window.sessionStorage.setItem(RELOADED_FOR_RESTART_AT, "5000");
    const { unmount } = render(<Chat project="projects/other" />);
    await act(async () => {
      await flush();
    });
    expect(screen.queryByTestId("chat-cut-off")).toBeNull();
    expect(screen.getByLabelText("Message")).toHaveValue("");
    unmount();

    turn({ text: "fade the intro", at: 1_000 });
    setTabPerson("person-ben");
    render(<Chat project={PROJECT} />);
    await act(async () => {
      await flush();
    });
    expect(screen.queryByTestId("chat-cut-off")).toBeNull();
    expect(screen.getByLabelText("Message")).toHaveValue("");
  });

  it("gives nothing back after a reload that was not for a restart", async () => {
    turn({ text: "fade the intro", at: 9_000 });
    window.sessionStorage.setItem(RELOADED_FOR_RESTART_AT, "5000");
    render(<Chat project={PROJECT} />);
    await act(async () => {
      await flush();
    });
    expect(screen.queryByTestId("chat-cut-off")).toBeNull();
    expect(screen.getByLabelText("Message")).toHaveValue("");
    expect(window.sessionStorage.getItem(TURN_IN_FLIGHT)).toBeNull();
  });

  it("remembers what was typed while the turn runs, forgets it when it ends, and drops the note on the next send", async () => {
    turn({ text: "fade the intro", at: 1_000 });
    window.sessionStorage.setItem(RELOADED_FOR_RESTART_AT, "5000");
    let finish: () => void = () => undefined;
    sendMessageMock.mockReturnValue(new Promise<void>((r) => (finish = r)));
    const user = userEvent.setup();
    render(<Chat selection={{ start: 0, end: 1 }} project={PROJECT} />);
    await act(async () => {
      await flush();
    });
    await user.click(screen.getByRole("button", { name: /send/i }));
    // The wire text carries the selection; the box gets back what was typed.
    expect(sendMessageMock.mock.calls[0][0]).toMatch(/^\[apply to .*\] fade the intro$/);
    expect(JSON.parse(window.sessionStorage.getItem(TURN_IN_FLIGHT) ?? "{}")).toMatchObject({
      text: "fade the intro",
      person: "person-ana",
      project: PROJECT,
    });
    expect(screen.queryByTestId("chat-cut-off")).toBeNull();
    await act(async () => {
      finish();
      await flush();
    });
    expect(window.sessionStorage.getItem(TURN_IN_FLIGHT)).toBeNull();
  });

  it("keeps a failed send, so a restart that follows can still give it back", async () => {
    sendMessageMock.mockRejectedValue("Failed to fetch");
    const user = userEvent.setup();
    render(<Chat />);
    await act(async () => {
      await flush();
    });
    await user.type(screen.getByLabelText("Message"), "louder");
    await user.click(screen.getByRole("button", { name: /send/i }));
    await act(async () => {
      await flush();
    });
    const kept = JSON.parse(window.sessionStorage.getItem(TURN_IN_FLIGHT) ?? "{}");
    expect(kept.text).toBe("louder");
    expect(typeof kept.failedAt).toBe("number");
  });
});

describe("Chat, when the chosen model is gone", () => {
  beforeEach(() => {
    sendMessageMock.mockReset().mockResolvedValue(undefined);
    getActiveProviderMock.mockReset().mockResolvedValue("anthropic");
    getActiveModelMock.mockReset().mockResolvedValue("");
    setActiveModelMock.mockReset().mockResolvedValue(undefined);
    window.localStorage.clear();
  });

  const RETIRED =
    "ai error: model unavailable: the model provider has no model " +
    "`claude-opus-4-1-20250805` (HTTP 404); it may have been retired. " +
    "Choose another model in Settings; this provider's default is " +
    "`claude-sonnet-5-5`.";

  async function sendAndFail() {
    const user = userEvent.setup();
    const onOpenSettings = vi.fn();
    render(<Chat onOpenSettings={onOpenSettings} />);
    await act(async () => {
      await flush();
    });
    await user.type(screen.getByLabelText("Message"), "make it louder");
    await user.click(screen.getByRole("button", { name: /send/i }));
    return { user, onOpenSettings };
  }

  it("offers the default, and switches only when asked", async () => {
    sendMessageMock.mockRejectedValue(RETIRED);
    getActiveModelMock.mockResolvedValue("claude-opus-4-1-20250805");
    const { user } = await sendAndFail();

    const use = await screen.findByTestId("chat-error-use-default");
    expect(use.textContent).toBe("Use claude-sonnet-5-5");
    const banner = screen.getByTestId("chat-error");
    expect(banner.textContent).toContain("claude-opus-4-1-20250805");
    expect(banner.textContent).toMatch(/retired/);
    expect(banner.textContent).not.toContain("HTTP");
    expect(screen.getByTestId("chat-error-open-settings")).toBeInTheDocument();
    expect(setActiveModelMock).not.toHaveBeenCalled();

    await user.click(use);

    expect(setActiveModelMock).toHaveBeenCalledTimes(1);
    expect(setActiveModelMock).toHaveBeenCalledWith(
      "anthropic",
      "claude-sonnet-5-5",
    );
    // Good news, so a neutral notice and not the red alert (#1457).
    const notice = await screen.findByTestId("chat-notice");
    expect(notice.textContent).toContain("Now using");
    expect(notice).toHaveAttribute("role", "status");
    expect(screen.queryByTestId("chat-error")).toBeNull();
    expect(screen.queryByTestId("chat-error-use-default")).toBeNull();
    // The dropdown in Settings reads this, so the two agree.
    expect(
      window.localStorage.getItem(`${MODEL_STORAGE_KEY_PREFIX}anthropic`),
    ).toBe("claude-sonnet-5-5");

    // And Retry sends the same message again, on the new model.
    sendMessageMock.mockReset().mockResolvedValue(undefined);
    await user.click(screen.getByRole("button", { name: "Retry" }));
    await waitFor(() =>
      expect(sendMessageMock).toHaveBeenCalledWith("make it louder"),
    );
    expect(screen.queryByTestId("chat-notice")).toBeNull();
  });

  // An agent profile can pin its own model. Switching the global one would
  // not change what the profile sends, so offering to is offering nothing.
  it("offers no switch when the failing model is not the one chosen globally", async () => {
    sendMessageMock.mockRejectedValue(RETIRED);
    getActiveModelMock.mockResolvedValue("claude-haiku-5-5");
    await sendAndFail();

    await screen.findByTestId("chat-error-open-settings");
    // Wait for the lookup to have answered before asserting an absence.
    await waitFor(() => expect(getActiveModelMock).toHaveBeenCalled());
    await act(async () => {
      await flush();
    });
    expect(screen.queryByTestId("chat-error-use-default")).toBeNull();
    expect(setActiveModelMock).not.toHaveBeenCalled();
  });

  it("says so when selecting the default fails", async () => {
    sendMessageMock.mockRejectedValue(RETIRED);
    getActiveModelMock.mockResolvedValue("claude-opus-4-1-20250805");
    setActiveModelMock.mockRejectedValue("keychain is locked");
    const { user } = await sendAndFail();

    await user.click(await screen.findByTestId("chat-error-use-default"));

    await waitFor(() =>
      expect(screen.getByTestId("chat-error").textContent).toMatch(
        /Could not select claude-sonnet-5-5.*keychain is locked/,
      ),
    );
  });

  it("opens Settings from the banner", async () => {
    sendMessageMock.mockRejectedValue(RETIRED);
    getActiveModelMock.mockResolvedValue("claude-opus-4-1-20250805");
    const { user, onOpenSettings } = await sendAndFail();

    await user.click(await screen.findByTestId("chat-error-open-settings"));
    expect(onOpenSettings).toHaveBeenCalledTimes(1);
  });

  it("leaves other failures as they were", async () => {
    sendMessageMock.mockRejectedValue(
      "ai error: the model provider returned an error (500): overloaded",
    );
    await sendAndFail();

    const banner = await screen.findByTestId("chat-error");
    expect(banner.textContent).toContain("overloaded");
    expect(screen.queryByTestId("chat-error-use-default")).toBeNull();
    expect(screen.queryByTestId("chat-error-open-settings")).toBeNull();
    expect(getActiveModelMock).not.toHaveBeenCalled();
  });
});

describe("Chat retry (#736)", () => {
  it("draws one user bubble however many times the message is sent", async () => {
    sendMessageMock.mockClear();
    sendMessageMock.mockRejectedValueOnce("the model fell over");
    const user = userEvent.setup();
    render(<Chat />);
    await act(async () => {
      await flush();
    });
    await user.type(screen.getByLabelText("Message"), "Hello, are you there?");
    await user.click(screen.getByRole("button", { name: /send/i }));
    await act(async () => {
      await flush();
    });
    await screen.findByTestId("chat-error");

    sendMessageMock.mockResolvedValueOnce(undefined);
    await user.click(screen.getByRole("button", { name: /retry/i }));
    await act(async () => {
      await flush();
    });

    expect(sendMessageMock).toHaveBeenCalledTimes(2);
    expect(sendMessageMock.mock.calls[1][0]).toBe("Hello, are you there?");
    expect(screen.getAllByText("Hello, are you there?")).toHaveLength(1);
  });

  // #1204: the selection reached the cut tools rounded to 10 ms, which
  // undid the snap, and the snap toggle never reached them at all.
  describe("what a message tells the assistant about the timeline", () => {
    const send = async (props: Parameters<typeof Chat>[0]) => {
      const user = userEvent.setup();
      render(<Chat {...props} />);
      await act(async () => {
        await flush();
      });
      await user.type(screen.getByLabelText("Message"), "cut this");
      await user.click(screen.getByRole("button", { name: /send/i }));
      return sendMessageMock.mock.calls[0][0] as string;
    };

    it("sends the selection to the millisecond", async () => {
      expect(await send({ selection: { start: 1.2344, end: 63.5006 } })).toBe(
        "[apply to 0:01.234-1:03.501] cut this",
      );
    });

    it("asks for snapped cuts while the snap toggle is on, with or without a selection", async () => {
      expect(await send({ selection: { start: 1, end: 2 }, snapToZero: true })).toBe(
        "[apply to 0:01.000-0:02.000] [snap cuts to zero crossings] cut this",
      );
      sendMessageMock.mockClear();
      document.body.innerHTML = "";
      expect(await send({ snapToZero: true })).toBe("[snap cuts to zero crossings] cut this");
    });

    it("says nothing about snapping while the toggle is off", async () => {
      expect(await send({ selection: { start: 1, end: 2 } })).not.toContain("snap");
    });
  });

  it("rounds a wire time to the millisecond before splitting off the minutes", () => {
    expect(wireTime(59.9996)).toBe("1:00.000");
    expect(wireTime(0)).toBe("0:00.000");
    expect(wireTime(3599.0005)).toBe("59:59.001");
  });
  /**
   * #1454. A turn that ran steps and then failed keeps those steps in the
   * conversation, so Retry sending the message again would do them twice:
   * "raise the gain 3 dB" becomes +6 dB.
   */
  describe("Retry after a failure (#1454)", () => {
    async function sendThenFail(withStep: boolean) {
      const user = userEvent.setup();
      render(<Chat />);
      await act(async () => {
        await flush();
      });
      sendMessageMock.mockImplementation(async () => {
        if (withStep) {
          act(() => {
            cbs.toolCall.forEach((cb) => cb("gain", "t1"));
            cbs.toolCallEnd.forEach((cb) => cb("t1", true));
          });
        }
        throw "ai error: provider overloaded (HTTP 529)";
      });
      await user.type(screen.getByLabelText("Message"), "raise the gain 3 dB");
      await user.click(screen.getByRole("button", { name: /send/i }));
      await screen.findByRole("button", { name: "Retry" });
      return user;
    }

    it("asks the model to carry on once a step has run, and keeps asking", async () => {
      const user = await sendThenFail(true);
      sendMessageMock.mockReset().mockRejectedValue("ai error: provider overloaded (HTTP 529)");
      await user.click(screen.getByRole("button", { name: "Retry" }));
      await waitFor(() => expect(sendMessageMock).toHaveBeenLastCalledWith(RETRY_CONTINUE_TEXT));

      // That retry ran nothing and failed too: the steps are still in the
      // conversation, so the next Retry carries on again.
      await screen.findByRole("button", { name: "Retry" });
      sendMessageMock.mockReset().mockResolvedValue(undefined);
      await user.click(screen.getByRole("button", { name: "Retry" }));
      await waitFor(() => expect(sendMessageMock).toHaveBeenLastCalledWith(RETRY_CONTINUE_TEXT));
      // One bubble for what the person typed, however many retries.
      expect(screen.getAllByText("raise the gain 3 dB")).toHaveLength(1);
    });

    it("sends the message again when nothing had run", async () => {
      const user = await sendThenFail(false);
      sendMessageMock.mockReset().mockResolvedValue(undefined);
      await user.click(screen.getByRole("button", { name: "Retry" }));
      await waitFor(() => expect(sendMessageMock).toHaveBeenLastCalledWith("raise the gain 3 dB"));
    });
  });

  it("does not send while an input method is composing (#1454)", async () => {
    render(<Chat />);
    const box = screen.getByLabelText("Message");
    fireEvent.change(box, { target: { value: "にほん" } });
    fireEvent.keyDown(box, { key: "Enter", isComposing: true });
    expect(sendMessageMock).not.toHaveBeenCalled();
    fireEvent.keyDown(box, { key: "Enter" });
    await waitFor(() => expect(sendMessageMock).toHaveBeenCalledWith("にほん"));
  });

  // WebKit (the macOS webview) commits the candidate after
  // `compositionend`: `isComposing` is false and only keyCode 229 says so.
  it("does not send on the Enter that commits an input method's candidate in WebKit", async () => {
    render(<Chat />);
    const box = screen.getByLabelText("Message");
    fireEvent.change(box, { target: { value: "にほん" } });
    fireEvent.keyDown(box, { key: "Enter", keyCode: 229 });
    expect(sendMessageMock).not.toHaveBeenCalled();
    expect(box).toHaveValue("にほん");
  });

  it("gives the box its focus back when a turn it started from ends (#1456)", async () => {
    let finish: () => void = () => undefined;
    sendMessageMock.mockImplementation(() => new Promise<void>((r) => (finish = r)));
    render(<Chat />);
    await act(async () => {
      await flush();
    });
    const box = screen.getByLabelText("Message");
    box.focus();
    fireEvent.change(box, { target: { value: "make it louder" } });
    fireEvent.keyDown(box, { key: "Enter" });
    await waitFor(() => expect(box).toBeDisabled());
    // jsdom keeps focus on a disabled control; a webview drops it to the page.
    const elsewhere = document.body.appendChild(document.createElement("input"));
    elsewhere.focus();
    elsewhere.blur();
    elsewhere.remove();
    expect(document.activeElement).toBe(document.body);

    await act(async () => {
      finish();
      await flush();
    });
    await waitFor(() => expect(box).toHaveFocus());
  });

  it("leaves focus where the person moved it during a turn (#1456)", async () => {
    let finish: () => void = () => undefined;
    sendMessageMock.mockImplementation(() => new Promise<void>((r) => (finish = r)));
    render(<Chat />);
    await act(async () => {
      await flush();
    });
    const box = screen.getByLabelText("Message");
    box.focus();
    fireEvent.change(box, { target: { value: "make it louder" } });
    fireEvent.keyDown(box, { key: "Enter" });
    await waitFor(() => expect(box).toBeDisabled());
    const elsewhere = document.body.appendChild(document.createElement("input"));
    elsewhere.focus();
    await act(async () => {
      finish();
      await flush();
    });
    await waitFor(() => expect(box).not.toBeDisabled());
    expect(elsewhere).toHaveFocus();
    elsewhere.remove();
  });

  it("names the slash list and chooses a row by click, as Tab then Enter does (#1456)", async () => {
    render(<Chat />);
    const box = screen.getByLabelText("Message");
    fireEvent.change(box, { target: { value: "/" } });
    const list = screen.getByRole("listbox", { name: "Commands" });
    const options = screen.getAllByRole("option");
    expect(list).toContainElement(options[0]);
    expect(box).toHaveAttribute("aria-activedescendant", options[0].id);
    expect(options[0]).toHaveAttribute("aria-selected", "true");
    fireEvent.keyDown(box, { key: "ArrowDown" });
    expect(box).toHaveAttribute("aria-activedescendant", options[1].id);

    // A button's Enter and Space arrive as a click, with no mousedown.
    fireEvent.click(options[1]);
    expect(screen.queryByRole("listbox")).toBeNull();
    // An empty query lists the first commands in order, so row 1 is the second.
    expect((box as HTMLTextAreaElement).value).toBe(COMMANDS[1].prompt);
    expect(box).not.toHaveAttribute("aria-activedescendant");
  });

  it("puts the Tools popover after its button, where Tab goes next (#1456)", () => {
    render(<Chat />);
    const toggle = screen.getByTestId("capabilities-toggle");
    fireEvent.click(toggle);
    const menu = screen.getByTestId("capabilities-menu");
    expect(toggle.compareDocumentPosition(menu) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it("leaves the person where they scrolled while a reply streams in (#1454)", async () => {
    const user = userEvent.setup();
    let finish: () => void = () => undefined;
    sendMessageMock.mockImplementation(() => new Promise<void>((r) => (finish = r)));
    render(<Chat />);
    await act(async () => {
      await flush();
    });
    await user.type(screen.getByLabelText("Message"), "describe the mix");
    await user.click(screen.getByRole("button", { name: /send/i }));

    const scroller = screen.getByTestId("chat-scroller");
    Object.defineProperty(scroller, "scrollHeight", { configurable: true, value: 2000 });
    Object.defineProperty(scroller, "clientHeight", { configurable: true, value: 400 });
    // Scrolled up to read.
    scroller.scrollTop = 100;
    fireEvent.scroll(scroller);
    act(() => cbs.textDelta.forEach((cb) => cb("More text arrives. ")));
    expect(scroller.scrollTop).toBe(100);

    // Back at the end, the text is followed again.
    scroller.scrollTop = 1600;
    fireEvent.scroll(scroller);
    act(() => cbs.textDelta.forEach((cb) => cb("And more. ")));
    expect(scroller.scrollTop).toBe(2000);
    await act(async () => finish());
  });

});
