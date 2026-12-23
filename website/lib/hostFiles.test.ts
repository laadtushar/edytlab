/**
 * The files Cloudflare reads in place of `next.config.mjs`'s rules.
 *
 * The site is a static export served by Cloudflare Workers static assets
 * (`wrangler.jsonc`), which runs neither `redirects()` nor `headers()`.
 * `scripts/write-host-files.mjs` turns them into `_redirects` and `_headers`
 * after the build, and `worker/` serves byte ranges for the videos, which
 * static assets alone answer with the whole file. These tests run the
 * script's functions on the rules and on `public/`, so a rule that would
 * not reach Cloudflare fails here rather than on the live site.
 */

import { readFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

import { describe, expect, it } from "vitest";

import nextConfig from "../next.config.mjs";
import {
  FEED_TYPE,
  HSTS,
  LIMITS,
  NEXT_STATIC_CACHE,
  WORKERS_DEV,
  headerRules,
  headersFile,
  listFiles,
  redirectsFile,
  trailingSlashRedirects,
} from "../scripts/write-host-files.mjs";
import { parseRange, partsFor, sliceStream } from "../worker/range.js";

const SITE = fileURLToPath(new URL("../", import.meta.url));
const PUBLIC = join(SITE, "public");
const MEDIA_CACHE = "public, max-age=86400, stale-while-revalidate=604800";
const PNG = Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);

/** `public/` plus the files the export adds, standing in for `out/`. */
const files = [
  ...listFiles(PUBLIC),
  "/index.html",
  "/about.html",
  "/blog.html",
  "/blog/a-post.html",
  "/404.html",
  "/_not-found.html",
  "/opengraph-image",
  "/blog/a-post/opengraph-image",
  "/blog/a-post/twitter-image",
  "/blog/b-post/opengraph-image",
  "/blog/b-post/twitter-image",
  "/blog/feed.xml",
  "/_next/static/chunks/x.js",
].sort();
const readHead = (f: string) => (/image$/.test(f) ? PNG : Buffer.from("<!DOCTYPE"));

async function rules() {
  return headerRules((await nextConfig.headers?.()) ?? [], files, readHead) as [string, Record<string, string>][];
}

/** The header a path gets: Cloudflare's matching, reduced to what these rules use. */
function headerFor(all: [string, Record<string, string>][], path: string, name: string): string[] {
  return all
    .filter(([pattern]) => {
      if (pattern.startsWith("https://")) return false;
      const re = new RegExp(
        "^" + pattern.replace(/[.+?^${}()|[\]\\]/g, "\\$&").replace(/\*/g, ".*").replace(/:[A-Za-z]\w*/g, "[^/]+") + "$",
      );
      return re.test(path);
    })
    .flatMap(([, h]) => (h[name] === undefined ? [] : [h[name]]));
}

describe("_redirects", () => {
  it("carries every redirect in next.config.mjs as a 308", async () => {
    const next = (await nextConfig.redirects?.()) ?? [];
    const lines = redirectsFile(next);
    expect(lines).toEqual(next.map((r) => `${r.source} ${r.destination} 308`));
  });

  it("moves /page/ to /page with a 308, as Vercel did, and leaves / and the 404 alone", () => {
    const lines = redirectsFile(trailingSlashRedirects(files));
    expect(lines).toContain("/about/ /about 308");
    expect(lines).toContain("/blog/a-post/ /blog/a-post 308");
    expect(lines.some((l: string) => l.startsWith("/index/") || l.startsWith("/404/") || l.startsWith("/_not-found/"))).toBe(false);
  });

  it("refuses a pattern it cannot carry over", () => {
    expect(() => redirectsFile([{ source: "/old/:slug", destination: "/new", permanent: true }])).toThrow(/pattern/);
  });
});

describe("_headers", () => {
  it("gives every image and video in public/ the media cache rule, as next.config.mjs does", async () => {
    const all = await rules();
    const media = listFiles(PUBLIC).filter((f) => /\.(?:png|jpe?g|gif|webp|avif|svg|ico|mp4|webm|vtt)$/.test(f));
    expect(media.length).toBeGreaterThan(10);
    for (const f of media) expect(headerFor(all, f, "Cache-Control"), f).toEqual([MEDIA_CACHE]);
  });

  it("leaves pages, the feed and the sitemap to the default", async () => {
    const all = await rules();
    for (const f of ["/about.html", "/blog/feed.xml", "/sitemap.xml", "/robots.txt"]) {
      expect(headerFor(all, f, "Cache-Control"), f).toEqual([]);
    }
  });

  it("marks /_next/static immutable and sends HSTS everywhere", async () => {
    const all = await rules();
    expect(headerFor(all, "/_next/static/chunks/x.js", "Cache-Control")).toEqual([NEXT_STATIC_CACHE]);
    expect(headerFor(all, "/about", "Strict-Transport-Security")).toEqual([HSTS]);
  });

  it("types the extensionless card images and the feed", async () => {
    const all = await rules();
    for (const f of ["/opengraph-image", "/blog/a-post/opengraph-image", "/blog/b-post/twitter-image"]) {
      expect(headerFor(all, f, "Content-Type"), f).toEqual(["image/png"]);
    }
    expect(all.map(([p]) => p)).toContain("/blog/:slug/opengraph-image");
    expect(headerFor(all, "/blog/feed.xml", "Content-Type")).toEqual([FEED_TYPE]);
  });

  it("keeps the workers.dev copy out of search results", async () => {
    const all = await rules();
    expect(all.find(([p]) => p === WORKERS_DEV)?.[1]).toEqual({ "X-Robots-Tag": "noindex" });
  });

  it("stays inside Cloudflare's limits", async () => {
    const all = await rules();
    expect(all.length).toBeLessThanOrEqual(LIMITS.headerRules);
    for (const line of headersFile(all)) expect(line.length).toBeLessThanOrEqual(LIMITS.headerLineChars);
  });
});

describe("wrangler.jsonc", () => {
  const config = JSON.parse(
    readFileSync(join(SITE, "wrangler.jsonc"), "utf8").replace(/^\s*\/\/.*$/gm, ""),
  ) as { assets: { run_worker_first: string[]; not_found_handling: string; html_handling: string } };

  it("sends every video in public/ to the range worker, and nothing else", () => {
    const videos = listFiles(PUBLIC).filter((f) => f.endsWith(".mp4"));
    const routed = (f: string) =>
      config.assets.run_worker_first.some((p) => new RegExp("^" + p.replace(/\./g, "\\.").replace(/\*/g, "[^/]*") + "$").test(f));
    for (const v of videos) expect(routed(v), v).toBe(true);
    expect(routed("/about")).toBe(false);
    expect(routed("/demos/x.jpg")).toBe(false);
  });

  it("answers a missing page with 404.html and status 404", () => {
    expect(config.assets.not_found_handling).toBe("404-page");
  });
});

describe("byte ranges (worker/range.js)", () => {
  const size = 1000;
  it.each([
    ["bytes=0-99", { start: 0, end: 99 }],
    ["bytes=900-", { start: 900, end: 999 }],
    ["bytes=-100", { start: 900, end: 999 }],
    ["bytes=950-5000", { start: 950, end: 999 }],
    ["bytes=-5000", { start: 0, end: 999 }],
  ])("%s", (header, want) => {
    expect(parseRange(header, size)).toEqual(want);
  });

  it.each([null, "", "items=0-1", "bytes=0-1,5-6", "bytes=-", "bytes=50-10"])("sends the whole file for %s", (header) => {
    expect(parseRange(header, size)).toBeNull();
  });

  it.each(["bytes=1000-", "bytes=5000-6000", "bytes=-0"])("refuses %s with 416", (header) => {
    expect(parseRange(header, size)).toBe("bad");
  });

  it.each([
    // [start, end, partSize, size] -> parts
    [0, 1, 10, 25, [{ index: 0, from: 0, to: 1, whole: false }]],
    [0, 24, 10, 25, [{ index: 0, from: 0, to: 9, whole: true }, { index: 1, from: 0, to: 9, whole: true }, { index: 2, from: 0, to: 4, whole: true }]],
    [13, 24, 10, 25, [{ index: 1, from: 3, to: 9, whole: false }, { index: 2, from: 0, to: 4, whole: true }]],
    [5, 14, 10, 25, [{ index: 0, from: 5, to: 9, whole: false }, { index: 1, from: 0, to: 4, whole: false }]],
    [20, 20, 10, 25, [{ index: 2, from: 0, to: 0, whole: false }]],
  ])("parts for bytes %i-%i (part %i, file %i)", (start, end, partSize, size, want) => {
    expect(partsFor(start, end, partSize, size)).toEqual(want);
  });

  it("parts cover the range exactly, byte for byte", () => {
    const size = 1000, partSize = 64;
    for (const [start, end] of [[0, 999], [63, 64], [500, 999], [999, 999], [1, 998]]) {
      const got = partsFor(start, end, partSize, size).flatMap((p) =>
        Array.from({ length: p.to - p.from + 1 }, (_, k) => p.index * partSize + p.from + k),
      );
      expect(got).toEqual(Array.from({ length: end - start + 1 }, (_, k) => start + k));
    }
  });

  it("cuts exactly the asked-for bytes across chunk edges", async () => {
    const bytes = Uint8Array.from({ length: 100 }, (_, i) => i);
    const body = new ReadableStream<Uint8Array>({
      start(c) {
        for (let i = 0; i < 100; i += 7) c.enqueue(bytes.subarray(i, i + 7));
        c.close();
      },
    });
    const got = new Uint8Array(await new Response(sliceStream(body, 10, 52)).arrayBuffer());
    expect([...got]).toEqual([...bytes.subarray(10, 53)]);
  });
});
