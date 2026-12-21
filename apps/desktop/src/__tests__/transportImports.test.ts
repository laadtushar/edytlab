/**
 * Only the Tauri transport imports `@tauri-apps/*` (#389), and only the
 * HTTP transport calls `fetch` or opens an `EventSource` (ADR 0013 §9).
 *
 * The frontend reaches its backend through `src/lib/transport`, so the
 * hosted mode can swap in an HTTP implementation of the same interface
 * (`docs/saas-evaluation.md` §4(d)). A direct `@tauri-apps` import
 * anywhere else would keep working on desktop and silently break there.
 * A `fetch` or `EventSource` anywhere else is the same mistake the other
 * way round: it would reach the server without the project header, the
 * error mapping or the shared stream, and do nothing on the desktop.
 * This reads the authored source, not the tests.
 */

import { readdirSync, readFileSync } from "node:fs";
import { extname, join, relative, sep } from "node:path";
import { describe, expect, it } from "vitest";

const SRC = join(process.cwd(), "src");
const ALLOWED = ["lib", "transport", "tauri.ts"].join("/");
const HTTP_ALLOWED = ["lib", "transport", "http.ts"].join("/");

function sources(dir: string = SRC): string[] {
  return readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
    const path = join(dir, entry.name);
    if (entry.isDirectory()) {
      return entry.name === "__tests__" || entry.name === "node_modules" ? [] : sources(path);
    }
    if (![".ts", ".tsx"].includes(extname(path))) return [];
    if (/\.test\.tsx?$/.test(path)) return [];
    return [path];
  });
}

/** `from "@tauri-apps/…"`, a bare `import "@tauri-apps/…"`, `import("…")` or `require("…")`. */
const TAURI_IMPORT = /(?:\bfrom\s*|\bimport\s*\(?\s*|\brequire\s*\(\s*)["']@tauri-apps\//;

/** A call to `fetch` (bare, `window.` or `globalThis.`) or any mention of `EventSource` in code. */
const HTTP_USE = /\bfetch\s*\(|\bEventSource\b/;

/** Whether any line of code, comments removed, matches `pattern`. */
function codeMatches(source: string, pattern: RegExp): boolean {
  const noBlocks = source.replace(/\/\*[\s\S]*?\*\//g, (b) => b.replace(/[^\n]/g, " "));
  return noBlocks
    .split("\n")
    .some((line) => pattern.test(line.replace(/(^|\s)\/\/.*$/, "$1")));
}

function importsTauri(source: string): boolean {
  return codeMatches(source, TAURI_IMPORT);
}

function usesHttp(source: string): boolean {
  return codeMatches(source, HTTP_USE);
}

describe("@tauri-apps is imported only by the Tauri transport", () => {
  it("reads some source, and the transport itself is among it", () => {
    const files = sources().map((f) => relative(SRC, f).split(sep).join("/"));
    expect(files.length).toBeGreaterThan(20);
    expect(files).toContain(ALLOWED);
  });

  it("is imported nowhere else outside the tests", () => {
    const offenders = sources()
      .filter((f) => relative(SRC, f).split(sep).join("/") !== ALLOWED)
      .filter((f) => importsTauri(readFileSync(f, "utf8")))
      .map((f) => relative(SRC, f));
    expect(
      offenders,
      `Go through \`transport\` from src/lib/transport instead, so a hosted build can swap it.`,
    ).toEqual([]);
  });

  it("sees an import, so a silent scan means there is none", () => {
    for (const line of [
      'import { invoke } from "@tauri-apps/api/core";',
      "import {\n  open,\n} from '@tauri-apps/plugin-dialog';",
      'import "@tauri-apps/api/mocks";',
      'const m = await import("@tauri-apps/api/event");',
    ]) {
      expect(importsTauri(line), line).toBe(true);
    }
    for (const fine of [
      '// import { invoke } from "@tauri-apps/api/core";',
      " * mentions @tauri-apps/api/core in prose",
      'import { transport } from "./transport";',
    ]) {
      expect(importsTauri(fine), fine).toBe(false);
    }
  });
});

describe("fetch and EventSource are used only by the HTTP transport", () => {
  it("reads the HTTP transport, and it does use them", () => {
    const http = sources().find((f) => relative(SRC, f).split(sep).join("/") === HTTP_ALLOWED);
    expect(http, HTTP_ALLOWED).toBeDefined();
    expect(usesHttp(readFileSync(http as string, "utf8"))).toBe(true);
  });

  it("is used nowhere else outside the tests", () => {
    const offenders = sources()
      .filter((f) => relative(SRC, f).split(sep).join("/") !== HTTP_ALLOWED)
      .filter((f) => usesHttp(readFileSync(f, "utf8")))
      .map((f) => relative(SRC, f));
    expect(
      offenders,
      `Go through \`transport.invoke\` and \`transport.listen\` from src/lib/transport instead.`,
    ).toEqual([]);
  });

  it("sees a use, so a silent scan means there is none", () => {
    for (const line of [
      'const r = await fetch("/api/x");',
      "window.fetch (url)",
      "globalThis.fetch(url, init)",
      "const es = new EventSource(url);",
      "type S = typeof EventSource;",
    ]) {
      expect(usesHttp(line), line).toBe(true);
    }
    for (const fine of [
      '// const r = await fetch("/api/x");',
      "/* opens an EventSource, in prose */",
      "const prefetched = refetch;",
      "queryClient.refetchQueries()",
    ]) {
      expect(usesHttp(fine), fine).toBe(false);
    }
  });
});
