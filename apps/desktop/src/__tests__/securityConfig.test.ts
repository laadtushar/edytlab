// @vitest-environment node
/**
 * The webview's two security settings may not drift back (#334).
 *
 * `csp: null` let the webview run and fetch anything, and an asset scope
 * of `**` let it read any file the user can read — so the first injection
 * in a chat UI that renders model output would have been local file read
 * plus exfiltration. The policy was verified in the real WebKitGTK
 * webview (waveform, preview, compare, spectrogram worker, fonts all
 * working; a remote fetch and `/etc/hostname` refused), and every e2e test
 * runs under it. This pins the parts that make it a policy.
 *
 * Since #1370 the window reads files only through the loopback media server
 * (`commands/media.rs`), which serves what the app's read scope
 * (`host::read_scope`) allows; the asset protocol is gone, and stays gone.
 */

import { readFileSync } from "node:fs";
import { resolve } from "node:path";

import { describe, expect, it } from "vitest";

const conf = JSON.parse(
  readFileSync(resolve(__dirname, "../../src-tauri/tauri.conf.json"), "utf8"),
) as {
  app: {
    security: {
      csp: Record<string, string> | string | null;
      assetProtocol?: unknown;
    };
  };
};
const { csp } = conf.app.security;
const cargoToml = readFileSync(resolve(__dirname, "../../src-tauri/Cargo.toml"), "utf8");

function sources(directive: string): string[] {
  if (!csp || typeof csp === "string") return [];
  return (csp[directive] ?? "").split(/\s+/).filter(Boolean);
}

describe("the shipped Content Security Policy", () => {
  it("exists", () => {
    expect(csp).not.toBeNull();
    expect(typeof csp).toBe("object");
  });

  it("defaults to the app's own origin", () => {
    expect(sources("default-src")).toEqual(["'self'"]);
  });

  it("runs only the app's own scripts", () => {
    const script = sources("script-src");
    expect(script).toContain("'self'");
    for (const unsafe of ["'unsafe-inline'", "'unsafe-eval'", "*", "http:", "https:", "data:", "blob:"]) {
      expect(script, `script-src must not allow ${unsafe}`).not.toContain(unsafe);
    }
  });

  it("loads images only from the app and in-page data, so the bundled ChatGPT logo needs no remote host", () => {
    // The logo files (assets/chatgpt/) are bundled: Vite emits each as a file
    // under /assets/ on the app's own origin (they are over its 4 kB inline
    // limit), which 'self' covers; a smaller build would inline them as data:,
    // which is listed too. Nothing here names a remote host, and the logo is
    // never fetched from OpenAI at runtime.
    const img = sources("img-src");
    expect(img).toContain("'self'");
    for (const source of img) {
      const local =
        source === "'self'" ||
        source === "data:" ||
        source === "blob:";
      expect(local, `img-src must not allow ${source}`).toBe(true);
    }
  });

  it("connects only to the app, its IPC and the loopback media server — nowhere remote", () => {
    // http://127.0.0.1:* is the media server: a spectrogram lane fetches its
    // file whole from it to decode (#1370). It answers CORS only for the
    // app's own origins, binds 127.0.0.1 only, and every URL carries a
    // per-run token.
    for (const source of sources("connect-src")) {
      const local =
        source === "'self'" ||
        source === "ipc:" ||
        source === "http://ipc.localhost" ||
        source === "http://127.0.0.1:*";
      expect(local, `connect-src allows ${source}`).toBe(true);
    }
  });

  it("plays media only from the app, blobs and the loopback media server", () => {
    // http://127.0.0.1:* is the mix player's media server (#1220): WebKitGTK
    // cannot stream from asset:, so the mix plays over loopback HTTP. The
    // server binds 127.0.0.1 only and every URL carries a per-run token.
    for (const source of sources("media-src")) {
      const local =
        source === "'self'" ||
        source === "blob:" ||
        source === "http://127.0.0.1:*";
      expect(local, `media-src allows ${source}`).toBe(true);
    }
  });

  it("allows no plugins, and no rebasing or form posts", () => {
    expect(sources("object-src")).toEqual(["'none'"]);
    expect(sources("base-uri")).toEqual(["'self'"]);
    expect(sources("form-action")).toEqual(["'none'"]);
  });
});

describe("the asset protocol", () => {
  it("is not configured: its scope lives in the app's code now (#1370)", () => {
    // The read scope starts at the app's own data directory, as this scope
    // did; projects, track sources and compare renders are granted at run
    // time, one directory or file at a time (`host::read_scope`).
    expect(conf.app.security.assetProtocol).toBeUndefined();
  });

  it("is not compiled in", () => {
    expect(cargoToml).not.toMatch(/protocol-asset/);
  });

  it("is named by no directive of the policy", () => {
    if (!csp || typeof csp === "string") throw new Error("no policy");
    for (const [directive, value] of Object.entries(csp)) {
      expect(value, directive).not.toMatch(/asset:|asset\.localhost/);
    }
  });
});
