// make-demo-videos.mjs must not exit 0 having encoded nothing because ONLY
// matched no story (an `8-demo-` prefix once did exactly that).
//
//   node --test apps/desktop/e2e-native/make-demo-videos.test.mjs
//
// The stories in results.json here have failed, so no case reaches ffmpeg.
import { test } from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const script = new URL("./make-demo-videos.mjs", import.meta.url).pathname;

function run(only) {
  const dir = mkdtempSync(join(tmpdir(), "demo-videos-test-"));
  try {
    writeFileSync(
      join(dir, "results.json"),
      JSON.stringify([
        { id: "8-demo-dj-mix", status: "fail" },
        { id: "8-demo-podcast", status: "fail" },
        { id: "1-other", status: "pass" },
      ]),
    );
    const env = { ...process.env, OUT: dir, DEST: join(dir, "dest"), FONT: process.execPath };
    delete env.ONLY;
    if (only !== undefined) env.ONLY = only;
    mkdirSync(env.DEST);
    return spawnSync(process.execPath, [script], { env, encoding: "utf8" });
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

test("ONLY matching no story exits non-zero and lists the valid slugs", () => {
  const r = run("nope");
  assert.notEqual(r.status, 0);
  assert.match(r.stderr, /matches no demo story/);
  assert.match(r.stderr, /dj-mix, podcast/);
});

test("an 8-demo- prefix is stripped, so the story id selects the story", () => {
  const r = run("8-demo-podcast");
  assert.equal(r.status, 0, r.stderr);
  assert.match(r.stdout, /skip podcast: the story failed/);
  assert.doesNotMatch(r.stdout, /dj-mix/);
});

test("a bare slug still selects", () => {
  const r = run("dj-mix");
  assert.equal(r.status, 0, r.stderr);
  assert.match(r.stdout, /skip dj-mix/);
});

test("an unset ONLY selects every demo", () => {
  const r = run(undefined);
  assert.equal(r.status, 0, r.stderr);
  assert.match(r.stdout, /skip dj-mix/);
  assert.match(r.stdout, /skip podcast/);
});
