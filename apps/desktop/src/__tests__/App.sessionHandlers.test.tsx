/**
 * The handlers in `App` that send their command through `useSession`
 * (ADR 0001): a template, the track-head actions, Save As, a take that
 * could not be kept, and a punch-in that landed. Each is one `edit` or
 * `move`, and what the module does with it (adopt the head, read the
 * tracks again, let go of held controls) is `useSession.session.test.tsx`;
 * these pin that App hands the right command over, and says when it failed.
 *
 * The real `App` runs with only the IPC boundary replaced.
 */

import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { clearMocks } from "@tauri-apps/api/mocks";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("wavesurfer.js", async () => (await import("./wavesurferMock")).wavesurferModule());

import { type Args, appAnswer, bootIpc, node, quiet, settle, voiceTrack } from "./appHarness";
import App from "../App";
import { held } from "./held";

const A = node(1);
const headLabel = (id: string): string => `head ${id.slice(0, 7)}`;

class Backend {
  calls = 0;
  head: string | null = A;
  tracks = [voiceTrack()];
  /** Every command the app sent, in order. */
  readonly sent: { cmd: string; args: Args }[] = [];
  /** Answers a test sets for one command. */
  readonly answers = new Map<string, (args: Args) => unknown>();
  private next = 10;

  count(cmd: string): number {
    return this.sent.filter((s) => s.cmd === cmd).length;
  }

  /** The head the next edit makes. */
  advance(): string {
    this.head = node(this.next++);
    return this.head;
  }

  handle = (cmd: string, args: Args = {}): unknown => {
    this.calls++;
    this.sent.push({ cmd, args });
    const answer = this.answers.get(cmd);
    if (answer) return answer(args);
    switch (cmd) {
      case "list_tracks":
        return this.tracks;
      case "get_session_head":
        return this.head;
      case "get_head_trail":
        return { head: null, trail: [], redo: [] };
      case "save_head_trail":
        return null;
      case "get_graph":
        return { nodes: [], head: this.head };
      case "list_templates":
        return [{ name: "podcast", description: "Two voices" }];
      case "apply_template":
      case "rename_track":
      case "duplicate_track":
      case "remove_track":
        return this.advance();
      default:
        return appAnswer(cmd);
    }
  };
}

let backend: Backend;

async function start(): Promise<void> {
  render(<App />);
  await waitFor(() =>
    expect(screen.getByTestId("status-bar-head")).toHaveTextContent(headLabel(A)),
  );
  await quiet(backend);
}

const banner = () => screen.findByTestId("render-error");

beforeEach(() => {
  backend = new Backend();
  bootIpc(backend);
});

afterEach(() => {
  cleanup();
  clearMocks();
  vi.restoreAllMocks();
});

describe("a template", () => {
  it("is applied as an edit, whose head the window adopts", async () => {
    backend.head = null;
    backend.tracks = [];
    render(<App />);
    fireEvent.click(await screen.findByTestId("empty-state-templates-button"));
    fireEvent.click(await screen.findByRole("button", { name: /podcast/ }));

    await waitFor(() => expect(backend.count("apply_template")).toBe(1));
    expect(backend.sent.find((s) => s.cmd === "apply_template")?.args).toEqual({ name: "podcast" });
    await waitFor(() =>
      expect(screen.getByTestId("status-bar-head")).toHaveTextContent(headLabel(backend.head!)),
    );
  });

  it("that the session refuses says why", async () => {
    backend.head = null;
    backend.tracks = [];
    backend.answers.set("apply_template", () => {
      throw "no such template";
    });
    render(<App />);
    fireEvent.click(await screen.findByTestId("empty-state-templates-button"));
    fireEvent.click(await screen.findByRole("button", { name: /podcast/ }));

    expect(await banner()).toHaveTextContent("no such template");
  });
});

describe("the track-head actions (#161)", () => {
  it.each([
    ["duplicate", "track-duplicate-0", "duplicate_track", { track: 0 }],
    ["remove", "track-remove-0", "remove_track", { track: 0 }],
  ])("%s is one edit, and its head is adopted", async (_, item, cmd, args) => {
    await start();
    fireEvent.click(screen.getAllByTestId("track-menu-btn-0")[0]);
    fireEvent.click(screen.getByTestId(item));

    await waitFor(() => expect(backend.count(cmd)).toBe(1));
    expect(backend.sent.find((s) => s.cmd === cmd)?.args).toEqual(args);
    await waitFor(() =>
      expect(screen.getByTestId("status-bar-head")).toHaveTextContent(headLabel(backend.head!)),
    );
  });

  it("rename is one edit with the name typed", async () => {
    await start();
    fireEvent.click(screen.getAllByTestId("track-menu-btn-0")[0]);
    fireEvent.click(screen.getByTestId("track-rename-0"));
    const input = screen.getByTestId("track-rename-input-0");
    fireEvent.change(input, { target: { value: "Host" } });
    fireEvent.keyDown(input, { key: "Enter" });

    await waitFor(() => expect(backend.count("rename_track")).toBe(1));
    expect(backend.sent.find((s) => s.cmd === "rename_track")?.args).toEqual({
      track: 0,
      name: "Host",
    });
  });

  it("a refused one says why", async () => {
    backend.answers.set("remove_track", () => {
      throw "track 0 does not exist";
    });
    await start();
    fireEvent.click(screen.getAllByTestId("track-menu-btn-0")[0]);
    fireEvent.click(screen.getByTestId("track-remove-0"));

    expect(await banner()).toHaveTextContent("track 0 does not exist");
  });
});

describe("Save As", () => {
  it("copies the project to the folder picked, as a move in the line", async () => {
    backend.answers.set("plugin:dialog|open", () => "/tmp/copy");
    backend.answers.set("save_project_as", () => ({
      files: 3,
      bytes: 2_000_000,
      skipped_cache_files: 1,
    }));
    const info = vi.spyOn(console, "info").mockImplementation(() => undefined);
    await start();

    fireEvent.click(screen.getByTestId("save-as-button"));

    await waitFor(() => expect(backend.count("save_project_as")).toBe(1));
    expect(backend.sent.find((s) => s.cmd === "save_project_as")?.args).toEqual({
      dest: "/tmp/copy",
    });
    await waitFor(() => expect(info).toHaveBeenCalledWith(expect.stringContaining("/tmp/copy")));
    // The recents list is read again for the copy.
    expect(backend.count("list_recent_projects")).toBeGreaterThan(1);
  });
});

describe("Save As waits for its own view write (#1336)", () => {
  it("sends save_project_as only once the view it flushed is written", async () => {
    backend.answers.set("plugin:dialog|open", () => "/tmp/copy");
    backend.answers.set("save_project_as", () => ({
      files: 1,
      bytes: 1,
      skipped_cache_files: 0,
    }));
    vi.spyOn(console, "info").mockImplementation(() => undefined);
    await start();
    const write = held<null>();
    const before = backend.count("save_view_state");
    backend.answers.set("save_view_state", () => write.promise);

    fireEvent.click(screen.getByTestId("save-as-button"));

    // The web server copies a project only with no request in flight: a
    // view write still on its way made Save As refuse.
    await waitFor(() => expect(backend.count("save_view_state")).toBe(before + 1));
    await settle();
    expect(backend.count("save_project_as")).toBe(0);
    await write.resolve(null);
    await waitFor(() => expect(backend.count("save_project_as")).toBe(1));
    const order = backend.sent.map((s) => s.cmd);
    expect(order.lastIndexOf("save_view_state")).toBeLessThan(order.indexOf("save_project_as"));
  });
});

describe("opening another project writes the view it leaves first (#1336)", () => {
  it("sends open_project only once the view of the project being left is written", async () => {
    backend.answers.set("plugin:dialog|open", () => "/tmp/other");
    backend.answers.set("open_project", () => ({ path: "/tmp/other", head: A }));
    await start();
    const write = held<null>();
    const before = backend.count("save_view_state");
    backend.answers.set("save_view_state", () => write.promise);

    fireEvent.click(screen.getByTestId("open-project-button"));

    // Fired during the open, a debounced write would land in the project
    // being opened; on the web, one still in flight made the open refuse.
    await waitFor(() => expect(backend.count("save_view_state")).toBe(before + 1));
    await settle();
    expect(backend.count("open_project")).toBe(0);
    await write.resolve(null);
    await waitFor(() => expect(backend.count("open_project")).toBe(1));
  });
});

describe("where a take is written (#1201)", () => {
  it("names no file for the take and loads the one the backend wrote", async () => {
    const take = "/projects/p/.audiograph/clipboard/abc.wav";
    backend.answers.set("start_recording", () => "recording");
    backend.answers.set("stop_recording", () => ({ path: take, sample_rate: 48000, channels: 1 }));
    backend.answers.set("batch_load", () => ({ tracks_loaded: 1, last_node_id: null, failures: [] }));
    await start();

    fireEvent.click(screen.getByTestId("record-btn"));
    await waitFor(() => expect(screen.getByTestId("record-btn")).toHaveTextContent("Stop"));
    fireEvent.click(screen.getByTestId("record-btn"));

    await waitFor(() => expect(backend.count("batch_load")).toBe(1));
    // A bare name from the window landed in the process's working directory.
    expect(backend.sent.find((s) => s.cmd === "stop_recording")?.args ?? {}).toEqual({});
    // The file is named by its bytes; the track is named for a person.
    expect(backend.sent.find((s) => s.cmd === "batch_load")?.args).toEqual({
      paths: [take],
      names: ["Recording 1"],
    });
  });

  it("names no file for a scheduled take either", async () => {
    backend.answers.set("timer_record", () => ({ cancelled: true }));
    await start();

    fireEvent.click(screen.getByTestId("timer-record-btn"));
    fireEvent.change(screen.getByTestId("timer-duration-sec"), { target: { value: "5" } });
    fireEvent.click(screen.getByTestId("timer-record-arm"));

    await waitFor(() => expect(backend.count("timer_record")).toBe(1));
    expect(backend.sent.find((s) => s.cmd === "timer_record")?.args).toEqual({
      startAfterSec: null,
      durationSec: 5,
    });
  });
});

describe("Stop on the header", () => {
  it("cancels an armed timed take instead of stopping a take it does not have", async () => {
    // Held until cancelled, as the backend's loop is.
    const timer = held<unknown>();
    backend.answers.set("timer_record", () => timer.promise);
    backend.answers.set("cancel_timer_record", () => {
      void timer.resolve({ path: null, cancelled: true, recorded: false });
      return null;
    });
    await start();

    fireEvent.click(screen.getByTestId("timer-record-btn"));
    fireEvent.change(screen.getByTestId("timer-start-min"), { target: { value: "10" } });
    fireEvent.click(screen.getByTestId("timer-record-arm"));
    await waitFor(() => expect(screen.getByTestId("record-btn")).toHaveTextContent("Stop"));

    fireEvent.click(screen.getByTestId("record-btn"));
    // Clicked again while the schedule winds down: one cancel, not two.
    fireEvent.click(screen.getByTestId("record-btn"));

    await waitFor(() => expect(backend.count("cancel_timer_record")).toBe(1));
    expect(backend.count("cancel_long_running_tool")).toBe(0);
    expect(backend.count("stop_recording")).toBe(0);
    await waitFor(() => expect(screen.getByTestId("record-btn")).not.toHaveTextContent("Stop"));
    expect(screen.queryByTestId("render-error")).toBeNull();
  });

  it("sends one stop when clicked twice while the take is being saved", async () => {
    const take = "/projects/p/.audiograph/clipboard/abc.wav";
    const stop = held<unknown>();
    backend.answers.set("start_recording", () => "recording");
    backend.answers.set("stop_recording", () => stop.promise);
    backend.answers.set("batch_load", () => ({ tracks_loaded: 1, last_node_id: null, failures: [] }));
    await start();

    fireEvent.click(screen.getByTestId("record-btn"));
    await waitFor(() => expect(screen.getByTestId("record-btn")).toHaveTextContent("Stop"));
    fireEvent.click(screen.getByTestId("record-btn"));
    fireEvent.click(screen.getByTestId("record-btn"));
    await waitFor(() => expect(backend.count("stop_recording")).toBe(1));
    await stop.resolve({ path: take, sample_rate: 48000, channels: 1 });

    await waitFor(() => expect(backend.count("batch_load")).toBe(1));
    expect(backend.count("stop_recording")).toBe(1);
    expect(screen.queryByTestId("render-error")).toBeNull();
  });
});

describe("a take a crash cut off (#1240)", () => {
  const cut = {
    file: ".take-abc.wav.part",
    duration_sec: 12,
    sample_rate: 48000,
    channels: 1,
    stopped_at_ms: Date.UTC(2026, 11, 22, 7, 40),
  };

  it("is offered as the project opens, and added as a recording", async () => {
    const path = "/projects/p/.audiograph/clipboard/abc.wav";
    backend.answers.set("interrupted_takes", () => [cut]);
    backend.answers.set("resolve_interrupted_take", () => ({ path }));
    backend.answers.set("batch_load", () => ({ tracks_loaded: 1, last_node_id: null, failures: [] }));
    await start();

    const offer = await screen.findByTestId("interrupted-take");
    expect(offer).toHaveTextContent("12s");
    fireEvent.click(within(offer).getByRole("button", { name: "Add to project" }));

    await waitFor(() => expect(backend.count("batch_load")).toBe(1));
    expect(backend.sent.find((s) => s.cmd === "resolve_interrupted_take")?.args).toEqual({
      file: cut.file,
      action: "add",
    });
    expect(backend.sent.find((s) => s.cmd === "batch_load")?.args).toEqual({
      paths: [path],
      names: ["Recording 1"],
    });
    await waitFor(() => expect(screen.queryByTestId("interrupted-take")).toBeNull());
  });

  it("is deleted only once the person confirms the discard", async () => {
    backend.answers.set("interrupted_takes", () => [cut]);
    backend.answers.set("resolve_interrupted_take", () => ({ discarded: true }));
    const confirm = vi.spyOn(window, "confirm").mockReturnValueOnce(false).mockReturnValueOnce(true);
    await start();

    const offer = await screen.findByTestId("interrupted-take");
    fireEvent.click(within(offer).getByRole("button", { name: "Discard" }));
    await waitFor(() => expect(confirm).toHaveBeenCalledTimes(1));
    await settle();
    expect(backend.count("resolve_interrupted_take")).toBe(0);
    expect(screen.getByTestId("interrupted-take")).toBeInTheDocument();

    fireEvent.click(within(offer).getByRole("button", { name: "Discard" }));
    await waitFor(() => expect(backend.count("resolve_interrupted_take")).toBe(1));
    expect(backend.sent.find((s) => s.cmd === "resolve_interrupted_take")?.args).toEqual({
      file: cut.file,
      action: "discard",
    });
    await waitFor(() => expect(screen.queryByTestId("interrupted-take")).toBeNull());
    confirm.mockRestore();
  });

  it("is left on disk when the offer is put off", async () => {
    backend.answers.set("interrupted_takes", () => [cut]);
    await start();

    const offer = await screen.findByTestId("interrupted-take");
    fireEvent.click(
      within(offer).getByRole("button", { name: "Decide next time the project opens" }),
    );
    await waitFor(() => expect(screen.queryByTestId("interrupted-take")).toBeNull());
    expect(backend.count("resolve_interrupted_take")).toBe(0);
  });

  it("stays offered, and says why, when it could not be put in place", async () => {
    backend.answers.set("interrupted_takes", () => [cut]);
    backend.answers.set("resolve_interrupted_take", () => {
      throw "disk full";
    });
    await start();

    const offer = await screen.findByTestId("interrupted-take");
    fireEvent.click(within(offer).getByRole("button", { name: "Add to project" }));
    expect(await banner()).toHaveTextContent("disk full");
    expect(screen.getByTestId("interrupted-take")).toBeInTheDocument();
    expect(backend.count("batch_load")).toBe(0);
  });
});

describe("a take that could not be kept", () => {
  it("says so when the recording could not be saved", async () => {
    backend.answers.set("start_recording", () => "recording");
    backend.answers.set("stop_recording", () => {
      throw "disk full";
    });
    await start();

    fireEvent.click(screen.getByTestId("record-btn"));
    await waitFor(() => expect(screen.getByTestId("record-btn")).toHaveTextContent("Stop"));
    fireEvent.click(screen.getByTestId("record-btn"));

    expect(await banner()).toHaveTextContent("could not be saved");
    expect(backend.count("batch_load")).toBe(0);
  });

  it("adds a take with a gap in it, and says how much is missing (#1203)", async () => {
    const take = "/projects/p/.audiograph/clipboard/abc.wav";
    backend.answers.set("start_recording", () => "recording");
    backend.answers.set("stop_recording", () => ({
      path: take,
      sample_rate: 48000,
      channels: 1,
      lost_sec: 1.5,
      device_error: false,
    }));
    backend.answers.set("batch_load", () => ({ tracks_loaded: 1, last_node_id: null, failures: [] }));
    await start();

    fireEvent.click(screen.getByTestId("record-btn"));
    await waitFor(() => expect(screen.getByTestId("record-btn")).toHaveTextContent("Stop"));
    fireEvent.click(screen.getByTestId("record-btn"));

    expect(await banner()).toHaveTextContent("1.5 s");
    expect(backend.count("batch_load")).toBe(1);
  });

  it("says so when a scheduled take failed", async () => {
    backend.answers.set("timer_record", () => {
      throw "no microphone";
    });
    await start();

    fireEvent.click(screen.getByTestId("timer-record-btn"));
    fireEvent.change(screen.getByTestId("timer-duration-sec"), { target: { value: "5" } });
    fireEvent.click(screen.getByTestId("timer-record-arm"));

    expect(await banner()).toHaveTextContent("no microphone");
  });
});

describe("a punch-in that landed", () => {
  it("reads the head it left in the line, and says how it was placed", async () => {
    const punched = node(50);
    backend.answers.set("get_view_state", () => ({ selection: [1, 2] }));
    backend.answers.set("get_recording_latency", () => ({
      devices: { host: "ALSA", output: "out", input: "in", out_sr: 48000, in_sr: 48000 },
      problem: null,
      latency: { latency_ms: 12, measured_at: Math.floor(Date.now() / 1000), source: "manual" },
    }));
    backend.answers.set("punch_record", () => {
      backend.head = punched;
      return {
        cancelled: false,
        head: punched,
        latency_ms: 12,
        latency_source: "manual",
      };
    });
    await start();

    fireEvent.click(screen.getByTestId("punch-btn"));
    const panel = await screen.findByTestId("punch-panel");
    const go = within(panel).getByTestId("punch-start");
    await waitFor(() => expect(go).toBeEnabled());
    await act(async () => {
      fireEvent.click(go);
    });
    await settle();

    // The head is the one the store reports after the punch, read in the line.
    await waitFor(() =>
      expect(screen.getByTestId("status-bar-head")).toHaveTextContent(headLabel(punched)),
    );
    expect(backend.count("punch_record")).toBe(1);
    // Applied in the project it was asked in: the notice says how.
    expect(await screen.findByTestId("punch-notice")).toBeInTheDocument();
    expect(screen.queryByTestId("render-error")).not.toBeInTheDocument();
  });
});

describe("Settings over the app (#1459)", () => {
  it("takes the keyboard: no undo behind it, and Escape closes it back to the gear", async () => {
    // What the Account tab reads.
    backend.answers.set("ml_runtime_status", () => ({ state: "missing", searched: [] }));
    backend.answers.set("ml_model_status", () => ({ model: "whisper-base", state: "not_downloaded", bytes: 0, size: 1 }));
    backend.answers.set("get_crash_reports", () => ({ enabled: false, available: false }));
    backend.answers.set("list_models_for", () => ({ models: [], source: "fallback", notice: null }));
    backend.answers.set("get_active_provider", () => "anthropic");
    backend.answers.set("get_active_model", () => "");
    await start();
    fireEvent.click(screen.getAllByTestId("track-menu-btn-0")[0]);
    fireEvent.click(screen.getByTestId("track-duplicate-0"));
    await waitFor(() =>
      expect(screen.getByTestId("status-bar-head")).toHaveTextContent(headLabel(backend.head!)),
    );
    const gear = screen.getByTestId("open-settings-button");
    gear.focus();
    fireEvent.click(gear);
    const dialog = await screen.findByRole("dialog", { name: "Settings" });
    await waitFor(() => expect(dialog).toContainElement(document.activeElement as HTMLElement));

    fireEvent.keyDown(document.activeElement!, { key: "z", ctrlKey: true });
    await act(async () => {});
    expect(backend.count("set_head_to")).toBe(0);

    // What App's own Escape (clear the selection) hangs on.
    const behind = vi.fn();
    window.addEventListener("keydown", behind);
    fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    window.removeEventListener("keydown", behind);
    expect(behind).not.toHaveBeenCalled();
    await waitFor(() => expect(screen.queryByTestId("settings")).toBeNull());
    await waitFor(() => expect(gear).toHaveFocus());

    fireEvent.keyDown(gear, { key: "z", ctrlKey: true });
    await waitFor(() => expect(backend.count("set_head_to")).toBe(1));
  });
});

describe("the error banner's Open Settings (#1459)", () => {
  async function refuseTemplate(message: string) {
    backend.head = null;
    backend.tracks = [];
    backend.answers.set("apply_template", () => {
      throw message;
    });
    render(<App />);
    fireEvent.click(await screen.findByTestId("empty-state-templates-button"));
    fireEvent.click(await screen.findByRole("button", { name: /podcast/ }));
    return banner();
  }

  it("is not offered for a failure that only says \"agent\"", async () => {
    const shown = await refuseTemplate("io error: /takes/agent-interview.wav is missing");
    expect(within(shown).queryByRole("button", { name: "Open Settings" })).toBeNull();
  });

  it("is offered when there is no agent", async () => {
    const shown = await refuseTemplate("no agent configured; call set_api_key first");
    expect(within(shown).getByRole("button", { name: "Open Settings" })).toBeInTheDocument();
  });
});
