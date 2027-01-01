// @vitest-environment node
/**
 * The window reads files only through the media server (#1370). When the
 * server cannot start, the address it would have had is an error, not an
 * `asset:` URL: the asset protocol is gone from the app, so such a URL could
 * only fail later, further from its cause.
 */

import { beforeEach, describe, expect, it, vi } from "vitest";

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));

vi.mock("@tauri-apps/api/core", async (importOriginal) => ({
  ...(await importOriginal<Record<string, unknown>>()),
  invoke,
  convertFileSrc: (p: string) => `asset://localhost/${encodeURIComponent(p)}`,
}));

import { forgetMediaServerForTests, tauriMediaUrl, tauriTransport } from "../lib/transport/tauri";

beforeEach(() => {
  forgetMediaServerForTests();
  invoke.mockReset();
});

describe("the desktop's media URLs", () => {
  it("come from the media server", async () => {
    invoke.mockResolvedValue("http://127.0.0.1:5000/tok");
    await expect(tauriMediaUrl("/p/a.wav")).resolves.toBe("http://127.0.0.1:5000/tok/file?p=%2Fp%2Fa.wav");
  });

  it("are an error when the server cannot start, never an asset: URL", async () => {
    invoke.mockRejectedValue(new Error("no port"));
    await expect(tauriMediaUrl("/p/a.wav")).rejects.toThrow("no port");
  });

  it("ask the server again after a failed start", async () => {
    invoke.mockRejectedValueOnce(new Error("no port")).mockResolvedValue("http://127.0.0.1:5000/tok");
    await expect(tauriMediaUrl("/p/a.wav")).rejects.toThrow();
    await expect(tauriMediaUrl("/p/a.wav")).resolves.toMatch(/^http:\/\/127\.0\.0\.1:5000\/tok\/file\?p=/);
  });

  it("have no file URL beside them", () => {
    expect("fileUrl" in tauriTransport).toBe(false);
  });
});
