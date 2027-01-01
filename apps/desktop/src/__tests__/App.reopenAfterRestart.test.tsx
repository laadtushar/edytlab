/**
 * After the hosted server restarts, the sign-in page reloads to trade the
 * Supabase session again and marks the tab (#1352). The app then reopens the
 * project the person was in, its most recent one, once.
 *
 * The real `App` runs here with only the IPC boundary replaced.
 */

import { act, cleanup, render, screen, waitFor } from "@testing-library/react";
import { clearMocks } from "@tauri-apps/api/mocks";
import { afterEach, describe, expect, it, vi } from "vitest";

vi.mock("wavesurfer.js", async () => (await import("./wavesurferMock")).wavesurferModule());

import { type Args, appAnswer, bootIpc, node, settle, voiceTrack } from "./appHarness";
import App from "../App";
import { REOPEN_AFTER_RESTART, REOPEN_WAITS_MS } from "../lib/restartRecovery";

const LATEST = "/projects/demo-song";

class Backend {
  readonly calls: { cmd: string; args: Args }[] = [];
  /** How many opens to refuse first, as the server does while the page's first reads run. */
  busyOpens = 0;
  /** A project whose open is refused every time, as while it stays busy. */
  alwaysBusy: string | null = null;
  /** The folder the picker answers with. */
  picked: string | null = null;
  constructor(private readonly recents: { path: string; name: string; missing?: boolean }[]) {}
  handle = (cmd: string, args: Args = {}): unknown => {
    this.calls.push({ cmd, args });
    switch (cmd) {
      case "list_recent_projects":
        return this.recents;
      // The folder picker, answered with the folder to open.
      case "plugin:dialog|open":
        return this.picked;
      case "open_project":
        if (this.busyOpens > 0 || args.path === this.alwaysBusy) {
          this.busyOpens -= 1;
          throw "your other project is still working; wait for it to finish";
        }
        return { path: args.path, head: node(1) };
      case "get_session_head":
        return node(1);
      case "get_node":
        return { id: args.id, parent: null };
      case "get_view_state":
        return {};
      case "list_tracks":
        return [voiceTrack()];
      case "get_graph":
        return { nodes: [], head: node(1) };
      default:
        return appAnswer(cmd);
    }
  };
  named(cmd: string): Args[] {
    return this.calls.filter((c) => c.cmd === cmd).map((c) => c.args);
  }
}

async function start(
  recents: { path: string; name: string; missing?: boolean }[],
  busyOpens = 0,
): Promise<Backend> {
  const backend = new Backend(recents);
  backend.busyOpens = busyOpens;
  bootIpc(backend);
  render(<App />);
  await waitFor(() => expect(backend.named("list_recent_projects").length).toBeGreaterThan(0));
  await settle();
  return backend;
}

afterEach(() => {
  cleanup();
  clearMocks();
  vi.restoreAllMocks();
  window.sessionStorage.clear();
});

describe("after a reload for a server restart", () => {
  it("reopens the most recent project once and clears the mark", async () => {
    window.sessionStorage.setItem(REOPEN_AFTER_RESTART, "1");
    const backend = await start([{ path: LATEST, name: "Demo song" }]);
    await waitFor(() => expect(backend.named("open_project")).toEqual([{ path: LATEST }]));
    expect(window.sessionStorage.getItem(REOPEN_AFTER_RESTART)).toBeNull();
    expect(screen.queryByTestId("render-error")).toBeNull();
  });

  /**
   * The server refuses an open while the same person's other calls run
   * (one project per person), and the page's first reads are running when
   * the list arrives: the reopen tries again rather than show the refusal.
   */
  it("tries again when the server is still busy with the page's first reads", async () => {
    window.sessionStorage.setItem(REOPEN_AFTER_RESTART, "1");
    const backend = await start([{ path: LATEST, name: "Demo song" }], 2);
    await waitFor(() => expect(backend.named("open_project")).toHaveLength(3), { timeout: 5_000 });
    await settle();
    expect(screen.queryByTestId("render-error")).toBeNull();
  });

  /**
   * A project the person opens while the reopen waits to try again wins:
   * the tries stop, so the project they were in does not replace it, and
   * the old project's last refusal is not shown over the new one.
   */
  it("stops trying once the person opens another project", async () => {
    window.sessionStorage.setItem(REOPEN_AFTER_RESTART, "1");
    const other = "/projects/other-song";
    const backend = new Backend([
      { path: LATEST, name: "Demo song" },
      { path: other, name: "Other song" },
    ]);
    backend.alwaysBusy = LATEST;
    backend.picked = other;
    // Fake time, still advancing on its own so `waitFor` polls as usual: the
    // reopen's waits pass in one jump instead of four real seconds.
    vi.useFakeTimers({ shouldAdvanceTime: true });
    try {
      bootIpc(backend);
      render(<App />);
      await waitFor(() => expect(backend.named("open_project")).toEqual([{ path: LATEST }]));
      await act(async () => {
        (await screen.findByTestId("open-project-button")).click();
      });
      await waitFor(() => expect(backend.named("open_project")).toContainEqual({ path: other }));
      // Longer than every wait of the reopen together (`REOPEN_WAITS_MS`).
      await act(async () => {
        await vi.advanceTimersByTimeAsync(REOPEN_WAITS_MS.reduce((a, b) => a + b, 0) + 750);
      });
      await settle();
      const opens = backend.named("open_project");
      expect(opens[opens.length - 1]).toEqual({ path: other });
      expect(opens.filter((a) => a.path === LATEST).length).toBeLessThan(5);
      expect(screen.queryByTestId("render-error")).toBeNull();
    } finally {
      vi.useRealTimers();
    }
  });

  it("opens nothing on an ordinary start", async () => {
    const backend = await start([{ path: LATEST, name: "Demo song" }]);
    expect(backend.named("open_project")).toEqual([]);
  });

  it("opens nothing when the most recent project cannot be reached", async () => {
    window.sessionStorage.setItem(REOPEN_AFTER_RESTART, "1");
    const backend = await start([{ path: LATEST, name: "Demo song", missing: true }]);
    expect(backend.named("open_project")).toEqual([]);
    expect(window.sessionStorage.getItem(REOPEN_AFTER_RESTART)).toBeNull();
  });
});
