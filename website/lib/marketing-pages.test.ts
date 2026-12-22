/**
 * The marketing routes against the files that back them.
 *
 * A footer link to a page that was renamed, or a launch-kit title that
 * grew past the platform's limit after an edit, is invisible to the
 * build: the first is a 404 for a visitor, the second a rejected
 * submission on launch day. Both are checked here against the real
 * files.
 */

import { existsSync, readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

import { describe, expect, it } from "vitest";

const WEBSITE = fileURLToPath(new URL("../", import.meta.url));
const MARKETING = join(WEBSITE, "..", "marketing");

const read = (path: string) => readFileSync(path, "utf8");

/** Internal `href="/..."` targets in a source file, without hashes. */
function internalHrefs(source: string): string[] {
  const out = new Set<string>();
  for (const m of source.matchAll(/href="(\/[^"#?]*)/g)) out.add(m[1]);
  return [...out];
}

/** The fenced code blocks of a markdown file, in order. */
function fences(markdown: string): string[] {
  return [...markdown.matchAll(/```[a-z]*\n([\s\S]*?)\n```/g)].map((m) => m[1]);
}

describe("footer and marketing pages", () => {
  const files = [
    "components/landing/footer.tsx",
    "app/press/page.tsx",
    "app/use-cases/dj/page.tsx",
    "app/use-cases/local-ai-audio-editor/page.tsx",
    "app/videos/page.tsx",
    "app/videos/[slug]/page.tsx",
    "app/about/page.tsx",
    "app/alternatives/audacity/page.tsx",
    "app/alternatives/adobe-audition/page.tsx",
    "app/compare/page.tsx",
    "components/compare/compare-matrix.tsx",
    "components/compare/disclaimer.tsx",
    "components/compare/last-verified.tsx",
    "components/landing/page-shell.tsx",
  ];

  it.each(files)("links only to routes that exist: %s", (file) => {
    for (const href of internalHrefs(read(join(WEBSITE, file)))) {
      if (href === "/") continue;
      const route = href.replace(/^\//, "");
      const isPage = existsSync(join(WEBSITE, "app", route, "page.tsx"));
      const isPublicFile = existsSync(join(WEBSITE, "public", route));
      expect(isPage || isPublicFile, `${file} links to ${href}`).toBe(true);
    }
  });

  it("links the footer to both use-case pages and the press page", () => {
    const footer = read(join(WEBSITE, "components/landing/footer.tsx"));
    expect(footer).toContain('href="/use-cases/dj"');
    expect(footer).toContain('href="/use-cases/local-ai-audio-editor"');
    // The footer's main row is a `links` array (`href: "/press"`); the
    // use-case group is JSX (`href="/use-cases/…"`). Either spelling counts.
    expect(footer).toMatch(/href(=|: )"\/press"/);
  });

  it("links the footer to the videos page", () => {
    expect(read(join(WEBSITE, "components/landing/footer.tsx"))).toMatch(/href(=|: )"\/videos"/);
  });

  it("links the footer to the about page, the comparison hub and both comparison pages", () => {
    const footer = read(join(WEBSITE, "components/landing/footer.tsx"));
    expect(footer).toContain('href="/about"');
    expect(footer).toContain('href="/compare"');
    expect(footer).toContain('href="/alternatives/audacity"');
    expect(footer).toContain('href="/alternatives/adobe-audition"');
  });

  it("links the hub from the header and from the home page's 'What it does' section", () => {
    expect(read(join(WEBSITE, "components/landing/site-nav.ts"))).toContain('href: "/compare"');
    expect(read(join(WEBSITE, "components/landing/comparison.tsx"))).toContain('href="/compare"');
  });

  it("serves every asset the press page offers for download", () => {
    const page = read(join(WEBSITE, "app/press/page.tsx"));
    const hrefs = [...page.matchAll(/href: "(\/[^"]+)"/g)].map((m) => m[1]);
    expect(hrefs.length).toBeGreaterThan(0);
    for (const href of hrefs) {
      expect(existsSync(join(WEBSITE, "public", href)), href).toBe(true);
    }
  });

  it("gives each new page its own canonical URL on the site origin", () => {
    const canonicals = [
      ["app/press/page.tsx", "/press"],
      ["app/use-cases/dj/page.tsx", "/use-cases/dj"],
      [
        "app/use-cases/local-ai-audio-editor/page.tsx",
        "/use-cases/local-ai-audio-editor",
      ],
    ] as const;
    for (const [file, path] of canonicals) {
      const source = read(join(WEBSITE, file));
      expect(source).toContain(`\`\${siteConfig.url}${path}\``);
      // The site-wide helper: the canonical path (resolved against the
      // layout's metadataBase) plus the feed link, like every other page.
      expect(source).toContain(`alternates: pageAlternates("${path}")`);
    }
  });

  it.each([
    ["app/about/page.tsx", "/about"],
    ["app/alternatives/audacity/page.tsx", "/alternatives/audacity"],
    ["app/alternatives/adobe-audition/page.tsx", "/alternatives/adobe-audition"],
    ["app/compare/page.tsx", "/compare"],
  ])("gives %s its own canonical and social card, through the helpers", (file, path) => {
    const source = read(join(WEBSITE, file));
    expect(source).toContain(`alternates: pageAlternates("${path}")`);
    expect(source).toContain(`...pageSocial("${path}"`);
  });

  it.each([
    ["app/docs/tools/page.tsx", "/docs/tools"],
    ["app/docs/api-reference/page.tsx", "/docs/api-reference"],
    ["app/docs/user-guide/page.tsx", "/docs/user-guide"],
  ])("gives the reference index %s its own canonical and social card", (file, path) => {
    const source = read(join(WEBSITE, file));
    expect(source).toContain(`canonical: "${path}"`);
    expect(source).toContain(`...pageSocial("${path}"`);
  });

  it.each([
    ["app/docs/tools/[area]/page.tsx", "TOOLS_BASE", "area"],
    ["app/docs/api-reference/[area]/page.tsx", "API_BASE", "area"],
    ["app/docs/user-guide/[section]/page.tsx", "USER_GUIDE_BASE", "page"],
  ])("builds the canonical and social card of every area page in %s from its own path", (file, base, v) => {
    // One file makes every area's page, so the path is computed from the
    // area, not written: `docsReference.test.ts` checks the result of each.
    const source = read(join(WEBSITE, file));
    expect(source).toContain(`const path = areaPath(${base}, ${v}.slug)`);
    expect(source).toContain("alternates: pageAlternates(path)");
    expect(source).toContain("...pageSocial(path");
  });

  it("links the reference indexes and the docs shell only to routes that exist", () => {
    // The reference pages link by computed paths (`components/docs`), so the
    // static check above sees none of them; these two pages and the shell
    // hold the literal ones.
    for (const file of ["app/docs/tools/page.tsx", "app/docs/api-reference/page.tsx", "app/docs/user-guide/page.tsx", "components/docs/doc-shell.tsx"]) {
      for (const href of internalHrefs(read(join(WEBSITE, file)))) {
        expect(existsSync(join(WEBSITE, "app", href.replace(/^\//, ""), "page.tsx")), `${file} links to ${href}`).toBe(true);
      }
    }
  });

  it("gives the videos page its own canonical and social card, through the helpers", () => {
    const source = read(join(WEBSITE, "app/videos/page.tsx"));
    expect(source).toContain('alternates: pageAlternates("/videos")');
    expect(source).toContain('...pageSocial("/videos"');
  });
});

/**
 * What the site says about its own analytics.
 *
 * Two marketing pages once said "no analytics on this website" while the
 * site ran Vercel Web Analytics and `/privacy`, one click away, said so.
 * Since the move to Cloudflare the site runs no analytics script of its own
 * (Google Analytics only in a build with a measurement ID, after consent),
 * so a claim of none can be true; what must not happen is a page wording it
 * differently from the privacy page. Every page says it through
 * `SITE_ANALYTICS` (`lib/siteAnalytics.ts`), and the layout mounts nothing
 * else that measures visits.
 */
describe("analytics claims", () => {
  /** "no analytics", "without tracking", "Vercel analytics" and the like. */
  const statesSiteAnalytics =
    /\b(?:no|without|zero)\s+(?:web\s+|site\s+)?(?:analytics|tracking|trackers)\b|\banalytics[- ]free\b|\bVercel\s+(?:Web\s+)?analytics\b|Speed Insights/i;

  /** Every hand-written source file that renders text for a visitor. */
  function siteSources(): string[] {
    const out: string[] = [];
    for (const dir of ["app", "components", "lib"]) {
      const root = join(WEBSITE, dir);
      for (const rel of readdirSync(root, { recursive: true })) {
        const name = String(rel);
        if (!/\.tsx?$/.test(name) || /\.test\.tsx?$/.test(name)) continue;
        out.push(join(dir, name));
      }
    }
    return out;
  }

  it("mounts no analytics but the consent-gated Google Analytics", () => {
    const layout = read(join(WEBSITE, "app/layout.tsx"));
    expect(layout).not.toMatch(/@vercel\/(?:analytics|speed-insights)/);
    expect(layout).toContain("<GoogleAnalyticsConsent");
    const pkg = read(join(WEBSITE, "package.json"));
    expect(pkg).not.toMatch(/@vercel\/(?:analytics|speed-insights)/);
  });

  it("states the site's analytics only through SITE_ANALYTICS, outside the privacy page", () => {
    // The privacy page is the disclosure itself and spells out what the site
    // does not load; every other page points to it.
    const own = [join("lib", "siteAnalytics.ts"), join("app", "privacy", "page.tsx")];
    const offenders = siteSources().filter(
      (file) => !own.includes(file) && statesSiteAnalytics.test(read(join(WEBSITE, file))),
    );
    expect(offenders).toEqual([]);
  });

  it.each([
    "app/privacy/page.tsx",
    "app/press/page.tsx",
    "app/use-cases/local-ai-audio-editor/page.tsx",
    "app/alternatives/adobe-audition/page.tsx",
    "app/alternatives/audacity/page.tsx",
  ])("%s uses SITE_ANALYTICS", (file) => {
    expect(read(join(WEBSITE, file))).toContain("{SITE_ANALYTICS}");
  });

  it.each(["app/press/page.tsx", "app/use-cases/local-ai-audio-editor/page.tsx"])(
    "%s links the privacy page beside it",
    (file) => {
      expect(read(join(WEBSITE, file))).toContain('href="/privacy"');
    },
  );

  it("names the host on the privacy page", () => {
    const privacy = read(join(WEBSITE, "app/privacy/page.tsx"));
    expect(privacy).toContain("served by Cloudflare");
    expect(privacy).toContain('href="https://www.cloudflare.com/privacypolicy/"');
  });
});

/** The body of a markdown file's `## <heading>` section, up to the next `## `. */
function section(markdown: string, heading: RegExp): string {
  const lines = markdown.split("\n");
  const start = lines.findIndex((l) => l.startsWith("## ") && heading.test(l.slice(3)));
  if (start < 0) throw new Error(`no section ${heading}`);
  const end = lines.findIndex((l, i) => i > start && l.startsWith("## "));
  return lines.slice(start + 1, end < 0 ? undefined : end).join("\n");
}

/** A post's length as X counts it: any link is 23 characters. */
const xLength = (post: string) => post.replace(/https?:\/\/\S+/g, "x".repeat(23)).length;

describe("launch kit limits", () => {
  const more = read(join(MARKETING, "social-kit/more.md"));

  it("keeps every Show HN title within 80 characters", () => {
    const text = section(more, /^6\. Show HN/);
    const titles = [...text.matchAll(/^\d\. `(Show HN: [^`]+)`/gm)].map(
      (m) => m[1],
    );
    expect(titles.length).toBeGreaterThan(0);
    for (const t of titles) expect(t.length, t).toBeLessThanOrEqual(80);
  });

  it("keeps the Product Hunt tagline within 60 and description within 260", () => {
    const [tagline, description] = fences(
      read(join(MARKETING, "launch/product-hunt.md")),
    );
    expect(tagline.length).toBeLessThanOrEqual(60);
    expect(description.length).toBeLessThanOrEqual(260);
  });

  it("keeps every post in the X thread and the single post within 280 characters", () => {
    const posts = fences(section(more, /^1\. X thread/));
    expect(posts.length).toBe(8);
    for (const p of posts) expect(xLength(p), p).toBeLessThanOrEqual(280);
  });

  it("names the exact links in the files that need them", () => {
    for (const file of [
      "launch/product-hunt.md",
      "launch/reddit.md",
      "social-kit/more.md",
      "social-kit/linkedin-posts.md",
      "press-kit.md",
    ]) {
      const text = read(join(MARKETING, file));
      expect(text, file).toContain("https://edytlab.com");
      expect(text, file).toContain(
        "https://github.com/laadtushar/edytlab/releases/latest",
      );
    }
  });
});
