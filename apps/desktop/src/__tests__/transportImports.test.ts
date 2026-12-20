/**
 * Only the Tauri transport imports `@tauri-apps/*` (#389).
 *
 * The frontend reaches its backend through `src/lib/transport`, so the
 * hosted mode can swap in an HTTP implementation of the same interface
 * (`docs/saas-evaluation.md` §4(d)). A direct `@tauri-apps` import
 * anywhere else would keep working on desktop and silently break there.
 * This reads the authored source, not the tests.
 */

import { readdirSync, readFileSync } from "node:fs";
import { extname, join, relative, sep } from "node:path";
import { describe, expect, it } from "vitest";

const SRC = join(process.cwd(), "src");
const ALLOWED = ["lib", "transport", "tauri.ts"].join("/");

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

function importsTauri(source: string): boolean {
  const noBlocks = source.replace(/\/\*[\s\S]*?\*\//g, (b) => b.replace(/[^\n]/g, " "));
  return noBlocks
    .split("\n")
    .some((line) => TAURI_IMPORT.test(line.replace(/(^|\s)\/\/.*$/, "$1")));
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
