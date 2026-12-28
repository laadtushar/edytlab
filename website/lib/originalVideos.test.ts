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
 *   byte-identical to an `.mp4` in an archived scripted folder. The
 *   archive is not in git (#939), so its digests are read from
 *   `marketing/media.json`;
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
const MEDIA = join(REPO, "marketing/media.json");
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

/** The SHA-256 of every archived `.mp4` in a folder whose name contains "scripted". */
function scriptedArchive(): string[] {
  const { files } = JSON.parse(readFileSync(MEDIA, "utf8")) as { files: { path: string; sha256: string }[] };
  return files
    .filter((f) => f.path.startsWith("marketing/archive/") && f.path.toLowerCase().endsWith(".mp4"))
    .filter((f) => f.path.split("/").slice(0, -1).some((dir) => /scripted/i.test(dir)))
    .map((f) => f.sha256);
}

const sha = (path: string) => createHash("sha256").update(readFileSync(path)).digest("hex");

describe("the site serves no scripted video", () => {
  const scripted = new Set(scriptedArchive());
  const served = SITE_DIRS.flatMap((d) => mp4sIn(join(REPO, d)));

  it("finds the archived scripted set and the served videos", () => {
    expect(scripted.size).toBeGreaterThan(0);
    expect(served.length).toBeGreaterThan(0);
  });

  it("serves no file that is byte-identical to an archived scripted one", () => {
    for (const p of served) {
      expect(scripted.has(sha(p)), `${p} is an archived scripted video`).toBe(false);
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
