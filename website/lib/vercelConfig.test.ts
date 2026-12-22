/**
 * Vercel deploys nothing (`vercel.json` → `git.deploymentEnabled: false`).
 *
 * The site moved to Cloudflare Workers static assets (`wrangler.jsonc`,
 * `.github/workflows/site-deploy.yml`): Vercel's Hobby plan allows personal
 * or non-commercial use only (https://vercel.com/legal/terms, section 4),
 * and the site will promote a paid hosted version. The Vercel project keeps
 * its last production deployment, built before the move, as the rollback
 * target while DNS points at Cloudflare, until the owner deletes the project
 * (docs/agents/website.md, "Hosting"). A new Vercel deployment from this
 * tree would serve a static export without the redirects and cache rules
 * Cloudflare reads from `_redirects` and `_headers`, so none may start:
 * not from `main`, not from a branch named for the website. `false`
 * switches automatic deployments off for every branch
 * (https://vercel.com/docs/project-configuration/git-configuration#git.deploymentenabled).
 */

import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

import { describe, expect, it } from "vitest";

const config = JSON.parse(
  readFileSync(fileURLToPath(new URL("../vercel.json", import.meta.url)), "utf8"),
) as { git?: { deploymentEnabled?: Record<string, boolean> | boolean } };

describe("vercel.json", () => {
  it("switches every automatic deployment off", () => {
    expect(config.git?.deploymentEnabled).toBe(false);
  });
});
