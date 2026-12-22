/**
 * The browser's transport speaks ADR 0013 §2's wire (§9 row 6).
 *
 * A fake `fetch` stands in for the server and a fake `EventSource` for the
 * event stream, so each test can answer a command or push a frame when it
 * likes. What the app relies on, and so what this holds: a failed command
 * rejects with the bare error string, a slow command's 202 resolves when
 * its `job://done` arrives, an `Unlisten` stops the handler, and the open
 * project rides along on every request.
 */

import { describe, expect, it, vi } from "vitest";

import type { ServerNotice } from "../lib/serverNotices";
import { createHttpTransport } from "../lib/transport/http";
import { transportKindOf } from "../lib/transport";

interface Call {
  url: string;
  init: RequestInit;
}

/** One `EventSource`, recording its URL and listeners; `emit` pushes a frame. */
class FakeEventSource {
  static instances: FakeEventSource[] = [];
  listeners = new Map<string, Set<(e: MessageEvent) => void>>();
  closed = false;
  constructor(
    public url: string,
    public init?: EventSourceInit,
  ) {
    FakeEventSource.instances.push(this);
  }
  addEventListener(name: string, listener: (e: MessageEvent) => void) {
    const set = this.listeners.get(name) ?? new Set();
    set.add(listener);
    this.listeners.set(name, set);
  }
  removeEventListener(name: string, listener: (e: MessageEvent) => void) {
    this.listeners.get(name)?.delete(listener);
  }
  close() {
    this.closed = true;
  }
  emit(name: string, payload: unknown) {
    const data = JSON.stringify(payload);
    for (const l of [...(this.listeners.get(name) ?? [])]) l({ data } as MessageEvent);
  }
}

function json(status: number, body: unknown): Response {
  return new Response(body === undefined ? "" : JSON.stringify(body), {
    status,
    headers: { "Content-Type": "application/json" },
  });
}

/** A transport over a fake server whose answers are `answer(call)`. */
function setup(answer: (call: Call) => Response | Promise<Response> = () => json(200, null)) {
  FakeEventSource.instances = [];
  const notices: ServerNotice[] = [];
  const calls: Call[] = [];
  const fetch = vi.fn((url: string | URL | Request, init?: RequestInit) => {
    const call = { url: String(url), init: init ?? {} };
    calls.push(call);
    return Promise.resolve(answer(call));
  });
  const transport = createHttpTransport({
    fetch: fetch as unknown as typeof globalThis.fetch,
    EventSource: FakeEventSource as unknown as typeof EventSource,
    document,
    onNotice: (n) => notices.push(n),
  });
  const stream = () => FakeEventSource.instances[FakeEventSource.instances.length - 1];
  return { transport, calls, stream, notices };
}

const header = (call: Call, name: string) => (call.init.headers as Record<string, string>)[name];

describe("invoke", () => {
  it("posts the args as JSON to the command's route and resolves with the result", async () => {
    const { transport, calls } = setup(() => json(200, { tracks: 2 }));
    await expect(transport.invoke("list_tracks", { headId: "n1" })).resolves.toEqual({ tracks: 2 });
    expect(calls[0].url).toBe("/api/cmd/list_tracks");
    expect(calls[0].init.method).toBe("POST");
    expect(JSON.parse(String(calls[0].init.body))).toEqual({ headId: "n1" });
    expect(header(calls[0], "Content-Type")).toBe("application/json");
  });

  it("sends an empty object when there are no args, and a unit result is null", async () => {
    const { transport, calls } = setup(() => new Response("", { status: 200 }));
    await expect(transport.invoke("stop_playback")).resolves.toBeNull();
    expect(calls[0].init.body).toBe("{}");
  });

  it("rejects with the bare error string, as a Tauri command does", async () => {
    const { transport } = setup(() => json(401, { error: "NO_SESSION" }));
    await expect(transport.invoke("get_session_head")).rejects.toBe("NO_SESSION");
  });

  it("rejects with the status when the body is not the server's error", async () => {
    const { transport } = setup(() => new Response("<html>Bad Gateway</html>", { status: 502 }));
    await expect(transport.invoke("x")).rejects.toBe("HTTP 502: <html>Bad Gateway</html>");
  });

  it("rejects with a string when the network fails", async () => {
    const { transport } = setup(() => Promise.reject(new TypeError("Failed to fetch")));
    await expect(transport.invoke("x")).rejects.toBe("Failed to fetch");
  });

  it("resolves a 202 when its job://done arrives, not before", async () => {
    const { transport, stream } = setup(() => json(202, { job: "j1" }));
    let settled = false;
    const result = transport.invoke("send_message", { text: "hi" }).finally(() => (settled = true));
    await vi.waitFor(() => expect(stream().listeners.get("job://done")?.size).toBe(1));
    await new Promise((r) => setTimeout(r, 0));
    expect(settled).toBe(false);

    stream().emit("job://done", { job: "other", result: "not mine" });
    stream().emit("job://done", { job: "j1", result: { reply: "done" } });
    await expect(result).resolves.toEqual({ reply: "done" });
  });

  it("rejects a 202 with the bare string when its job fails", async () => {
    const { transport, stream } = setup(() => json(202, { job: "j2" }));
    const result = transport.invoke("render_range", {});
    await new Promise((r) => setTimeout(r, 0));
    stream().emit("job://done", { job: "j2", error: "render busy" });
    await expect(result).rejects.toBe("render busy");
  });

  it("resolves a 202 whose job://done arrived before the 202 did", async () => {
    let answer!: (r: Response) => void;
    const { transport, stream } = setup(() => new Promise<Response>((r) => (answer = r)));
    const result = transport.invoke("send_message", {});
    await vi.waitFor(() => expect(answer).toBeDefined());
    stream().emit("job://done", { job: "early", result: 7 });
    answer(json(202, { job: "early" }));
    await expect(result).resolves.toBe(7);
  });
});

describe("the open project", () => {
  it("is sent with every request once open_project succeeds, and moves the stream", async () => {
    const { transport, calls, stream } = setup();
    await transport.invoke("list_recent_projects");
    expect(header(calls[0], "X-Edytlab-Project")).toBeUndefined();
    const first = stream();
    expect(first.url).toBe("/api/events?");

    const handler = vi.fn();
    await transport.listen("marker-changed", handler);
    await transport.invoke("open_project", { path: "p42" });
    await transport.invoke("list_tracks");
    expect(header(calls[2], "X-Edytlab-Project")).toBe("p42");

    expect(first.closed).toBe(true);
    expect(stream().url).toBe("/api/events?project=p42");
    expect(stream().init?.withCredentials).toBe(true);
    stream().emit("marker-changed", { id: 1 });
    expect(handler).toHaveBeenCalledWith({ payload: { id: 1 } });
  });

  it("is not changed by a failed open_project", async () => {
    const { transport, calls } = setup((c) =>
      c.url.endsWith("open_project") ? json(403, { error: "not yours" }) : json(200, null),
    );
    await expect(transport.invoke("open_project", { path: "theirs" })).rejects.toBe("not yours");
    await transport.invoke("list_tracks");
    expect(header(calls[1], "X-Edytlab-Project")).toBeUndefined();
  });

  it("follows save_project_as to its new project", async () => {
    const { transport, calls } = setup();
    await transport.invoke("save_project_as", { dest: "p7" });
    await transport.invoke("list_tracks");
    expect(header(calls[1], "X-Edytlab-Project")).toBe("p7");
  });

  it("names the project in file URLs", async () => {
    const { transport } = setup();
    expect(transport.fileUrl("/data/u/1/p/a b.wav")).toBe("/api/file?p=%2Fdata%2Fu%2F1%2Fp%2Fa+b.wav");
    await transport.invoke("open_project", { path: "p1" });
    expect(transport.fileUrl("/x.wav")).toBe("/api/file?project=p1&p=%2Fx.wav");
  });

  it("streams media from the same file URL, which answers Range (#1220)", async () => {
    const { transport } = setup();
    await expect(transport.mediaUrl("/data/u/1/p/a b.wav")).resolves.toBe(
      transport.fileUrl("/data/u/1/p/a b.wav"),
    );
  });
});

describe("listen", () => {
  it("shares one stream and hands each handler the JSON payload", async () => {
    const { transport, stream } = setup();
    const a = vi.fn();
    const b = vi.fn();
    await transport.listen("agent://text-delta", a);
    await transport.listen("tool-progress", b);
    expect(FakeEventSource.instances).toHaveLength(1);
    stream().emit("agent://text-delta", { text: "hi" });
    expect(a).toHaveBeenCalledWith({ payload: { text: "hi" } });
    expect(b).not.toHaveBeenCalled();
  });

  it("stops calling a handler once its Unlisten runs, and leaves the others", async () => {
    const { transport, stream } = setup();
    const a = vi.fn();
    const b = vi.fn();
    const stopA = await transport.listen("tool-progress", a);
    await transport.listen("tool-progress", b);
    stopA();
    stream().emit("tool-progress", 1);
    expect(a).not.toHaveBeenCalled();
    expect(b).toHaveBeenCalledTimes(1);
  });

  it("drops the stream's listener for an event nobody listens to any more", async () => {
    const { transport, stream } = setup();
    const stop = await transport.listen("marker-changed", vi.fn());
    expect(stream().listeners.get("marker-changed")?.size).toBe(1);
    stop();
    stop();
    expect(stream().listeners.get("marker-changed")?.size).toBe(0);
  });
});

describe("dialogs, drops and downloads", () => {
  it("is not native, so confirmAction uses the browser's own dialog", () => {
    expect(setup().transport.isNative()).toBe(false);
  });

  it("refuses a folder picker: projects are picked in the page", async () => {
    await expect(setup().transport.openDialog({ directory: true })).rejects.toMatch(/projectPicker/);
  });

  it("uploads each chosen file and resolves with the staged paths", async () => {
    const { transport, calls } = setup((c) =>
      json(200, { path: `/staged/${decodeURIComponent(c.url.slice(c.url.lastIndexOf("/") + 1))}` }),
    );
    const files = [new File(["a"], "a.wav"), new File(["b"], "b b.mp3")];
    const click = vi.spyOn(HTMLInputElement.prototype, "click").mockImplementation(function (
      this: HTMLInputElement,
    ) {
      expect(this.type).toBe("file");
      expect(this.multiple).toBe(true);
      expect(this.accept).toBe(".wav,.mp3");
      Object.defineProperty(this, "files", { value: files });
      this.dispatchEvent(new Event("change"));
    });
    const paths = await transport.openDialog({
      multiple: true,
      filters: [{ name: "Audio", extensions: ["wav", "mp3"] }],
    });
    click.mockRestore();
    expect(paths).toEqual(["/staged/a.wav", "/staged/b b.mp3"]);
    expect(calls.map((c) => [c.init.method, c.url])).toEqual([
      ["PUT", "/api/uploads/a.wav"],
      ["PUT", "/api/uploads/b%20b.mp3"],
    ]);
    expect(calls[0].init.body).toBe(files[0]);
  });

  // The server stores an upload under a name of its own, so the chosen
  // name is kept for the track (#1282).
  it("remembers each upload's chosen name for its staged path", async () => {
    let n = 0;
    const { transport } = setup(() => json(200, { path: `/staged/${(n += 1)}` }));
    const click = vi.spyOn(HTMLInputElement.prototype, "click").mockImplementation(function (
      this: HTMLInputElement,
    ) {
      Object.defineProperty(this, "files", {
        value: [new File(["a"], "Lead vocal.wav"), new File(["b"], "drums.mp3")],
      });
      this.dispatchEvent(new Event("change"));
    });
    const paths = await transport.openDialog({ multiple: true });
    click.mockRestore();
    expect(paths).toEqual(["/staged/1", "/staged/2"]);
    expect(transport.originalName("/staged/1")).toBe("Lead vocal.wav");
    expect(transport.originalName("/staged/2")).toBe("drums.mp3");
    expect(transport.originalName("/elsewhere/x.wav")).toBeUndefined();
  });

  it("resolves null when the picker is cancelled", async () => {
    const { transport } = setup();
    const click = vi.spyOn(HTMLInputElement.prototype, "click").mockImplementation(function (
      this: HTMLInputElement,
    ) {
      this.dispatchEvent(new Event("cancel"));
    });
    await expect(transport.openDialog({ multiple: false })).resolves.toBeNull();
    click.mockRestore();
  });

  it("rejects with the server's string when an upload is refused", async () => {
    const { transport } = setup(() => json(413, { error: "too large" }));
    const click = vi.spyOn(HTMLInputElement.prototype, "click").mockImplementation(function (
      this: HTMLInputElement,
    ) {
      Object.defineProperty(this, "files", { value: [new File(["a"], "a.wav")] });
      this.dispatchEvent(new Event("change"));
    });
    await expect(transport.openDialog({ multiple: false })).rejects.toBe("too large");
    click.mockRestore();
  });

  it("uploads dropped files and hands over the staged paths until unlistened", async () => {
    const { transport } = setup(() => json(200, { path: "/staged/x.wav" }));
    const handler = vi.fn();
    const stop = await transport.onFileDrop(handler);
    const drop = () => {
      const event = new Event("drop", { cancelable: true }) as DragEvent;
      Object.defineProperty(event, "dataTransfer", {
        value: { files: [new File(["x"], "x.wav")], types: ["Files"] },
      });
      document.dispatchEvent(event);
      return event;
    };
    expect(drop().defaultPrevented).toBe(true);
    await vi.waitFor(() => expect(handler).toHaveBeenCalledWith(["/staged/x.wav"]));
    expect(transport.originalName("/staged/x.wav")).toBe("x.wav");
    stop();
    drop();
    await new Promise((r) => setTimeout(r, 0));
    expect(handler).toHaveBeenCalledTimes(1);
  });

  it("saves into the project's exports and downloads it on reveal", async () => {
    const { transport } = setup();
    await transport.invoke("open_project", { path: "p1" });
    const out = await transport.saveDialog({ defaultPath: "export.wav" });
    expect(out).toBe("exports/export.wav");

    const clicked: { href: string | null; download: string }[] = [];
    const click = vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(function (
      this: HTMLAnchorElement,
    ) {
      clicked.push({ href: this.getAttribute("href"), download: this.download });
    });
    await transport.reveal(out ?? "");
    click.mockRestore();
    expect(clicked).toEqual([{ href: "/api/exports/export.wav?project=p1", download: "export.wav" }]);
  });
});

describe("the build's choice of transport", () => {
  it("is Tauri unless the build asks for http, and refuses anything else", () => {
    expect(transportKindOf(undefined)).toBe("tauri");
    expect(transportKindOf("")).toBe("tauri");
    expect(transportKindOf("tauri")).toBe("tauri");
    expect(transportKindOf("http")).toBe("http");
    expect(() => transportKindOf("htpp")).toThrow(/VITE_EDYTLAB_TRANSPORT/);
  });
});

describe("page-wide notices", () => {
  it("still rejects with the bare string, and reports the failures that concern the page", async () => {
    const answers: Response[] = [
      json(401, { error: "sign in first" }),
      new Response(JSON.stringify({ error: "too many requests; slow down and try again" }), {
        status: 429,
        headers: { "Retry-After": "7" },
      }),
      json(429, {
        error: "render limit reached for today",
        limit: "render",
        used: 7200,
        left: 0,
        budget: 7200,
        resetsAt: "2026-12-22T00:00:00Z",
      }),
      json(507, { error: "the server's storage is nearly full" }),
      json(409, { error: "reload the page to carry on", reload: true }),
      json(409, { error: "save a copy into a new, empty project" }),
      json(403, { error: "you are on the waitlist" }),
      json(400, { error: "bad id" }),
    ];
    const { transport, notices } = setup(() => answers.shift() as Response);
    const messages: unknown[] = [];
    for (let i = 0; i < 8; i++) messages.push(await transport.invoke("x").catch((e: unknown) => e));
    expect(messages).toEqual([
      "sign in first",
      "too many requests; slow down and try again",
      "render limit reached for today",
      "the server's storage is nearly full",
      "reload the page to carry on",
      "save a copy into a new, empty project",
      "you are on the waitlist",
      "bad id",
    ]);
    expect(notices).toEqual([
      { kind: "signedOut" },
      { kind: "rate", message: "too many requests; slow down and try again", retryAfterSeconds: 7 },
      {
        kind: "dailyLimit",
        message: "render limit reached for today",
        limit: "render",
        resetsAt: "2026-12-22T00:00:00Z",
      },
      { kind: "storageFull", message: "the server's storage is nearly full" },
      { kind: "reload", message: "reload the page to carry on" },
      { kind: "accountCheck" },
    ]);
  });

  it("reports a full disk from an upload too", async () => {
    const { transport, notices } = setup(() => json(507, { error: "the server's storage is nearly full" }));
    const input = document.createElement("input");
    const create = vi.spyOn(document, "createElement").mockReturnValueOnce(input);
    const file = new File(["x"], "a.wav", { type: "audio/wav" });
    Object.defineProperty(input, "files", { value: [file] });
    vi.spyOn(input, "click").mockImplementation(() => input.dispatchEvent(new Event("change")));
    await expect(transport.openDialog({})).rejects.toBe("the server's storage is nearly full");
    expect(notices).toEqual([{ kind: "storageFull", message: "the server's storage is nearly full" }]);
    create.mockRestore();
  });
});
