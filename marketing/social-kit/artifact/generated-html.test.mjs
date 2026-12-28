// The three #966 findings, checked on the bytes the pages are built from and,
// for the social-kit page, on the page build.mjs writes. The owner approved
// these generated-HTML byte changes on 2026-12-21 (#966).
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { spawnSync } from "node:child_process";
import test from "node:test";
import { fileURLToPath } from "node:url";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const KIT = path.resolve(HERE, "..");

// The SRI of cdnjs's marked 12.0.2 marked.min.js (sha384 of its bytes, 2026-12-21).
const MARKED = "https://cdnjs.cloudflare.com/ajax/libs/marked/12.0.2/marked.min.js";
const MARKED_SRI = "sha384-/TQbtLCAerC3jgaim+N78RZSDYV7ryeoBCVqTuzRrFec2akfBkHS7ACQ3PQhvMVi";

const scriptTags = (html) => html.match(/<script\b[^>]*\bsrc=[^>]*>/g) ?? [];

test("the built social-kit page loads every CDN script with integrity and crossorigin", () => {
  const out = path.join(HERE, "social-kit.html");
  const existed = fs.existsSync(out);
  const before = existed ? fs.readFileSync(out) : null;
  try {
    const run = spawnSync(process.execPath, [path.join(HERE, "build.mjs")], { encoding: "utf8" });
    assert.equal(run.status, 0, run.stderr);
    const tags = scriptTags(fs.readFileSync(out, "utf8"));
    assert.ok(tags.length > 0, "the page loads a script from a URL");
    for (const tag of tags) {
      assert.match(tag, /\bsrc="https:\/\//, tag);
      assert.match(tag, /\bintegrity="sha(?:256|384|512)-[A-Za-z0-9+/=]+"/, tag);
      assert.match(tag, /\bcrossorigin="anonymous"/, tag);
    }
    const marked = tags.find((t) => t.includes(MARKED));
    assert.ok(marked, "marked is pinned to 12.0.2");
    assert.ok(marked.includes(`integrity="${MARKED_SRI}"`), marked);
  } finally {
    if (existed) fs.writeFileSync(out, before);
    else fs.rmSync(out, { force: true });
  }
});

test("launch-hub.css sets each border-left once per rule", () => {
  const css = fs.readFileSync(path.join(HERE, "launch-hub.css"), "utf8");
  for (const rule of css.match(/[^{}]+\{[^{}]*\}/g) ?? []) {
    const n = (rule.match(/(?:^|[{;])\s*border-left\s*:/g) ?? []).length;
    assert.ok(n <= 1, `duplicate border-left in ${rule.trim().slice(0, 60)}`);
  }
});

test("the image template parses numbers with Number.parseFloat only", () => {
  const html = fs.readFileSync(path.join(KIT, "images/templates/image.html"), "utf8");
  assert.doesNotMatch(html, /(?<![.\w])parseFloat\(/);
  assert.ok(html.includes("Number.parseFloat("));
});
