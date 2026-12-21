/**
 * The site shows original videos only.
 *
 * An original video is a recording of the real app in which the
 * assistant's replies and tool calls came from a real model at recording
 * time. A scripted one (fake LLM, canned replies) is kept under
 * `marketing/archive/**` in a folder whose name says so, such as
 * `promo-v0.7.0/2026-10-22-scripted/`, and must never be served again.
 *
 * Two checks hold that to the files:
 *
 * - no `.mp4` the site serves (`public/videos/`, `public/demos/`) is
 *   byte-identical to an `.mp4` in an archived scripted folder;
 * - the recordings it serves are filmed live: the DJ demos
 *   (`public/demos/`), and the launch video and reels cut from them, come
 *   from `apps/desktop/e2e-native/stories/demos.mjs`, which registers its
 *   stories only when `ANTHROPIC_E2E_KEY` is set, so it cannot run
 *   against `fake-llm.mjs`.
 *
 * Until 2026-12-20 a third check read the v0.7.0 promo's footage notes
 * (`live`, and `toolu_` ids from the metering proxy). That footage was
 * retired from the tree with the promo, and the site had stopped serving
 * videos cut from it after v0.9.1; git history keeps both.
 */

import { createHash } from "node:crypto";
import { existsSync, readFileSync, readdirSync, statSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

import { describe, expect, it } from "vitest";

const REPO = fileURLToPath(new URL("../../", import.meta.url));
const SITE_DIRS = ["website/public/videos", "website/public/demos"];
const ARCHIVE = join(REPO, "marketing/archive");
const DEMOS_STORY = join(REPO, "apps/desktop/e2e-native/stories/demos.mjs");

function mp4sIn(dir: string): string[] {
  if (!existsSync(dir)) return [];
  const out: string[] = [];
  for (const name of readdirSync(dir)) {
    const path = join(dir, name);
    if (statSync(path).isDirectory()) out.push(...mp4sIn(path));
    else if (name.toLowerCase().endsWith(".mp4")) out.push(path);
  }
  return out;
}

/** Every `.mp4` under an archive folder whose name contains "scripted". */
function scriptedArchive(dir: string, inside = false): string[] {
  if (!existsSync(dir)) return [];
  const out: string[] = [];
  for (const name of readdirSync(dir)) {
    const path = join(dir, name);
    if (!statSync(path).isDirectory()) {
      if (inside && name.toLowerCase().endsWith(".mp4")) out.push(path);
      continue;
    }
    out.push(...scriptedArchive(path, inside || /scripted/i.test(name)));
  }
  return out;
}

const sha = (path: string) => createHash("sha256").update(readFileSync(path)).digest("hex");

describe("the site serves no scripted video", () => {
  const scripted = scriptedArchive(ARCHIVE);
  const served = SITE_DIRS.flatMap((d) => mp4sIn(join(REPO, d)));

  it("finds the archived scripted set and the served videos", () => {
    expect(scripted.length).toBeGreaterThan(0);
    expect(served.length).toBeGreaterThan(0);
  });

  it("serves no file that is byte-identical to an archived scripted one", () => {
    const bySize = new Map<number, string[]>();
    for (const p of scripted) {
      const size = statSync(p).size;
      bySize.set(size, [...(bySize.get(size) ?? []), p]);
    }
    for (const p of served) {
      const same = bySize.get(statSync(p).size);
      if (!same) continue;
      const mine = sha(p);
      for (const other of same) {
        expect(mine, `${p} is the archived scripted ${other}`).not.toBe(sha(other));
      }
    }
  });
});

describe("the demos the site serves are filmed against a real model", () => {
  const story = readFileSync(DEMOS_STORY, "utf8");

  it("registers the demo stories only when a real Anthropic key is set", () => {
    expect(story).toMatch(/^const KEY = process\.env\.ANTHROPIC_E2E_KEY;$/m);
    expect(story).toMatch(/^export default KEY \? demos\.map\([^\n]*\) : \[\];$/m);
    expect(story.match(/^export default /gm)).toHaveLength(1);
  });

  it("never loads the scripted model", () => {
    expect(story).not.toMatch(/fake-llm/);
  });
});
