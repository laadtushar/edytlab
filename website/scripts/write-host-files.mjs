#!/usr/bin/env node
/**
 * Writes `out/_redirects` and `out/_headers` for Cloudflare Workers static
 * assets, after `next build` has exported the site to `out/`.
 *
 * A static export runs neither `redirects()` nor `headers()` from
 * `next.config.mjs` (https://nextjs.org/docs/app/guides/static-exports),
 * so this turns those same rules into the two files Cloudflare reads
 * (https://developers.cloudflare.com/workers/static-assets/redirects/,
 * https://developers.cloudflare.com/workers/static-assets/headers/).
 * `next.config.mjs` stays the one list: `lib/redirects.test.ts` and
 * `lib/pageExperience.test.ts` check it, and `lib/hostFiles.test.ts`
 * checks that this script carries it over whole.
 *
 * It also adds what Vercel did on its own and Cloudflare does not:
 * - `Strict-Transport-Security: max-age=63072000` on every response, the
 *   value the live site sends;
 * - `/_next/static/*` immutable for a year, as Next marks those
 *   fingerprinted files;
 * - `X-Robots-Tag: noindex` on the `workers.dev` address, where a deploy is
 *   checked, so it never competes with www.edytlab.com in search results;
 * - `Content-Type: image/png` for the Open Graph and Twitter card images,
 *   which the export writes without an extension (`/opengraph-image`), so
 *   Cloudflare could not tell their type from the name.
 *
 * - a 308 from `/page/` to `/page` for every page, as Vercel sends (Cloudflare's
 *   own trailing-slash redirect is a 307).
 *
 * And it fails, rather than letting a deploy half-work, when the export
 * passes a Workers Free limit: 20,000 files, 25 MiB a file, 100 header
 * rules, 2,000 characters a header line, 2,000 static redirects
 * (https://developers.cloudflare.com/workers/platform/limits/#static-assets).
 */

import { mkdirSync, readdirSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { join, relative, sep } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

// The matcher Next compiles `headers()` sources with, so a file gets a rule
// here exactly when Next would have given it one.
import pathToRegexpModule from "next/dist/compiled/path-to-regexp/index.js";

const { pathToRegexp } = pathToRegexpModule;

export const LIMITS = {
  files: 20_000,
  fileBytes: 25 * 1024 * 1024,
  headerRules: 100,
  headerLineChars: 2_000,
  staticRedirects: 2_000,
};

export const HSTS = "max-age=63072000";
export const WORKERS_DEV = "https://:worker.:account.workers.dev/*";
export const FEED_TYPE = "application/rss+xml; charset=utf-8";
/** Where the video parts go in `out/`, and how big each is (see worker/index.js). */
export const RANGE_DIR = "_ranges";
export const PART_SIZE = 256 * 1024;
export const NEXT_STATIC_CACHE = "public,max-age=31536000,immutable";
const PNG_MAGIC = Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);

/** Every file under `dir`, as URL paths (`/demos/x.mp4`). */
export function listFiles(dir) {
  return readdirSync(dir, { recursive: true, withFileTypes: true })
    .filter((d) => d.isFile())
    .map((d) => "/" + relative(dir, join(d.parentPath, d.name)).split(sep).join("/"))
    .sort();
}

/** `_redirects`: one static line per rule, 308 for `permanent`, as Next answers. */
export function redirectsFile(rules) {
  const lines = rules.map(({ source, destination, permanent, statusCode }) => {
    if (/[:*(]/.test(source)) {
      throw new Error(`redirect source ${source} has a pattern; this script only carries literal paths over`);
    }
    const code = statusCode ?? (permanent ? 308 : 307);
    return `${source} ${destination} ${code}`;
  });
  if (lines.length > LIMITS.staticRedirects) {
    throw new Error(`${lines.length} redirects, over the ${LIMITS.staticRedirects} Cloudflare allows`);
  }
  return lines;
}

/**
 * `_headers` rules as `[pattern, {name: value}]`, in the order written.
 * A Next source that is a whole folder (`/demos/:path*`) becomes a splat;
 * any other source is matched against the exported files and each match
 * gets its own line, so a regular expression Cloudflare cannot read is
 * never needed.
 */
export function headerRules(nextRules, files, readHead) {
  const rules = new Map();
  const add = (pattern, name, value) => {
    const headers = rules.get(pattern) ?? {};
    if (headers[name] !== undefined && headers[name] !== value) {
      throw new Error(`${pattern} would get two ${name} values: ${headers[name]} and ${value}`);
    }
    headers[name] = value;
    rules.set(pattern, headers);
  };

  add("/*", "Strict-Transport-Security", HSTS);
  // The workers.dev address serves the same pages for checking a deploy;
  // it must not be indexed as a second copy of the site.
  add(WORKERS_DEV, "X-Robots-Tag", "noindex");
  add("/_next/static/*", "Cache-Control", NEXT_STATIC_CACHE);

  for (const { source, headers } of nextRules) {
    const folder = /^\/([\w-]+)\/:path\*$/.exec(source);
    const targets = folder
      ? [`/${folder[1]}/*`]
      : files.filter((f) =>
          pathToRegexp(source, [], { sensitive: false, delimiter: "/", strict: false }).test(f),
        );
    for (const target of targets) for (const { key, value } of headers) add(target, key, value);
  }

  // The feed: Next's route handler (app/blog/feed.xml/route.ts) sent this
  // type itself; a file named .xml would otherwise go out as application/xml.
  if (files.includes("/blog/feed.xml")) add("/blog/feed.xml", "Content-Type", FEED_TYPE);

  // The card images: extensionless PNGs. Those in a folder per post share
  // one placeholder rule (`/blog/:slug/opengraph-image`).
  // No extension: no dot before the last character of the last segment.
  const hasExtension = (f) => f.slice(f.lastIndexOf("/") + 1, -1).includes(".");
  const cards = files.filter((f) => !hasExtension(f) && readHead(f).equals(PNG_MAGIC));
  for (const f of cards) {
    const parts = f.split("/");
    const shared = parts.length > 3 && cards.filter((g) => g.split("/").length === parts.length).length > 1;
    const pattern = shared ? [...parts.slice(0, -2), ":slug", parts.at(-1)].join("/") : f;
    add(pattern, "Content-Type", "image/png");
  }

  if (rules.size > LIMITS.headerRules) {
    throw new Error(`${rules.size} header rules, over the ${LIMITS.headerRules} Cloudflare allows`);
  }
  return [...rules];
}

export function headersFile(rules) {
  const lines = rules.flatMap(([pattern, headers]) => [
    pattern,
    ...Object.entries(headers).map(([k, v]) => `  ${k}: ${v}`),
  ]);
  const long = lines.find((l) => l.length > LIMITS.headerLineChars);
  if (long) throw new Error(`header line over ${LIMITS.headerLineChars} characters: ${long.slice(0, 80)}...`);
  return lines;
}

/**
 * `/about/` moves to `/about` with a 308, as Vercel answers. Cloudflare's own
 * trailing-slash handling would send a 307 (temporary), so each page gets a
 * static line here; static lines are matched before that handling runs.
 */
export function trailingSlashRedirects(files) {
  return files
    .filter((f) => f.endsWith(".html") && !["/index.html", "/404.html", "/_not-found.html"].includes(f))
    .map((f) => {
      const page = f.slice(0, -".html".length);
      return { source: `${page}/`, destination: page, permanent: true };
    });
}

/** Fails on a file count or a file size Workers Free would refuse. */
export function checkFiles(dir, files) {
  if (files.length > LIMITS.files) throw new Error(`${files.length} files, over the ${LIMITS.files} Cloudflare allows`);
  const big = files.filter((f) => statSync(join(dir, f)).size > LIMITS.fileBytes);
  if (big.length) throw new Error(`over 25 MiB, which Cloudflare refuses: ${big.join(", ")}`);
}

async function main() {
  const site = fileURLToPath(new URL("../", import.meta.url));
  const out = join(site, "out");
  const { default: nextConfig } = await import(pathToFileURL(join(site, "next.config.mjs")).href);

  rmSync(join(out, RANGE_DIR), { recursive: true, force: true });
  const files = listFiles(out).filter((f) => f !== "/_headers" && f !== "/_redirects");
  checkFiles(out, files);

  const readHead = (f) => {
    const buf = readFileSync(join(out, f));
    return buf.subarray(0, PNG_MAGIC.length);
  };
  const redirects = redirectsFile([...((await nextConfig.redirects?.()) ?? []), ...trailingSlashRedirects(files)]);
  const headers = headersFile(headerRules((await nextConfig.headers?.()) ?? [], files, readHead));

  // The worker (worker/index.js) answers byte ranges for the videos. It needs
  // each one's size, which the asset response does not carry, and reads a
  // range from fixed-size parts of the file, so it never streams the bytes
  // before the range through its own code (the free plan allows 10 ms of CPU
  // a request, and the asset body arrives in 4 KiB chunks).
  const videos = files.filter((f) => /^\/(demos|videos)\/[^/]+\.mp4$/.test(f));
  let parts = 0;
  for (const f of videos) {
    const buf = readFileSync(join(out, f));
    mkdirSync(join(out, RANGE_DIR, f), { recursive: true });
    for (let i = 0; i * PART_SIZE < buf.length; i++, parts++) {
      writeFileSync(join(out, RANGE_DIR, f, `${i}.bin`), buf.subarray(i * PART_SIZE, (i + 1) * PART_SIZE));
    }
  }
  if (files.length + parts > LIMITS.files) throw new Error(`${files.length + parts} files with the video parts, over the ${LIMITS.files} Cloudflare allows`);
  const sizes = { partSize: PART_SIZE, files: Object.fromEntries(videos.map((f) => [f, statSync(join(out, f)).size])) };
  mkdirSync(join(site, ".cloudflare"), { recursive: true });
  writeFileSync(join(site, ".cloudflare", "video-sizes.json"), JSON.stringify(sizes, null, 2) + "\n");

  const banner = "# Generated by scripts/write-host-files.mjs from next.config.mjs. Do not edit.";
  writeFileSync(join(out, "_redirects"), [banner, ...redirects, ""].join("\n"));
  writeFileSync(join(out, "_headers"), [banner, ...headers, ""].join("\n"));
  console.log(`out/_redirects: ${redirects.length} redirects; out/_headers: ${headers.filter((l) => !l.startsWith(" ")).length} rules; ${files.length} files, plus ${parts} video parts`);
}

if (import.meta.url === pathToFileURL(process.argv[1]).href) {
  main().catch((e) => {
    console.error(e.message ?? e);
    process.exit(1);
  });
}
