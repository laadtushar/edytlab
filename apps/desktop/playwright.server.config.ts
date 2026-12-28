import { execFileSync } from "node:child_process";
import { chmodSync, mkdirSync, mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

import { defineConfig, devices } from "@playwright/test";

import {
  DEV_USER,
  EMPTY,
  FIXTURE,
  HEAD_ENV,
  MAIN,
  ROOT_ENV,
  SECRET_KEY,
  SITES,
  STANDIN,
  pageUrl,
  serverUrl,
  type Site,
} from "./e2e/server/server";

/**
 * The real frontend against the real server (ADR 0013 §9 rows 7 and 10): the
 * app built with `HttpTransport` and Supabase sign-in (`e2e/server/vite.config.ts`),
 * `edytlab-server` on temporary data roots, and a local stand-in for Supabase
 * Auth (`e2e/server/supabase-standin.mjs`), because the suite must not need
 * the network or a Supabase project. No IPC is mocked; every answer comes from
 * the Rust command bodies. See `playwright.config.ts` for why there are no
 * retries and the servers are never reused.
 *
 * Built first: `cargo build -p web-server --features stand-in-model --bin
 * edytlab-server --example e2e_fixture` (or point `EDYTLAB_TARGET_DIR` at another
 * target directory). The feature gives the chat sites their stand-in model.
 */
const target = process.env.EDYTLAB_TARGET_DIR ?? fileURLToPath(new URL("../../target/debug", import.meta.url));
const vite = fileURLToPath(new URL("./node_modules/.bin/vite", import.meta.url));
const viteConfig = "e2e/server/vite.config.ts";
/** The one browser build every site serves (`e2e/server/vite.config.ts`'s outDir). */
const dist = fileURLToPath(new URL("./e2e/server/.dist", import.meta.url));

// The config is loaded again in each worker: the root and the build are made
// once, in the first load, and handed on through the environment.
if (!process.env[ROOT_ENV]) {
  const root = mkdtempSync(join(tmpdir(), "edytlab-e2e-server-"));
  process.env[ROOT_ENV] = root;
  for (const dir of ["keys", ...SITES.map((s) => s.name)]) mkdirSync(join(root, dir));
  // A dev server with a data root opens only a project of the dev user's
  // own (`<data>/u/<user>/p/<id>/`, #1187), so each project goes there.
  for (const data of ["data-fixture", "data-empty"]) {
    const dir = devProject(root, data);
    mkdirSync(dir, { recursive: true });
    writeFileSync(join(dir, "project.json"), JSON.stringify({ name: data, created_at: new Date().toISOString() }));
  }
  // Written here, not in a global setup, because the servers below open it.
  process.env[HEAD_ENV] = execFileSync(join(target, "examples/e2e_fixture"), [devProject(root, "data-fixture")], {
    encoding: "utf8",
  }).trim();
  // Owner-only files outside the data roots, as the server requires.
  chmodSync(join(root, "keys"), 0o700);
  const sealing = join(root, "keys/secrets.key");
  writeFileSync(sealing, `e2e ${Buffer.alloc(32, 7).toString("base64")}\n`, { mode: 0o600 });
  writeFileSync(join(root, "keys/supabase.key"), SECRET_KEY, { mode: 0o600 });
  // One build serves every site; each preview only proxies elsewhere.
  execFileSync(vite, ["build", "--config", viteConfig], { stdio: "inherit" });
}
const root = process.env[ROOT_ENV] ?? "";
// The specs seed projects with the same fixture tool.
process.env.EDYTLAB_TARGET_DIR = target;

/** The dev user's one project in a dev server's data root. */
function devProject(root: string, data: string): string {
  return join(root, data, "u", DEV_USER, "p", "0e2e0000000000000000000000000000");
}

function devServer({ port }: { port: number }, project: string, data: string) {
  return {
    command:
      `${join(target, "edytlab-server")} --dev-user ${DEV_USER} --bind 127.0.0.1:${port} ` +
      `--data-root ${join(root, data)} --project ${project}`,
    url: `http://127.0.0.1:${port}/healthz`,
    reuseExistingServer: false,
    timeout: 60_000,
  };
}

function hosted(site: Site) {
  const selfServed = site.page === site.server;
  const server = {
    command:
      `${join(target, "edytlab-server")} --bind 127.0.0.1:${site.server} ` +
      `--supabase-url ${STANDIN.url} --origin ${pageUrl(site)} ` +
      `--data-root ${join(root, site.name)} --secrets-key-file ${join(root, "keys/secrets.key")} ` +
      `--supabase-secret-key-file ${join(root, "keys/supabase.key")} ${site.flags}` +
      // As deployed: the server sends the page, under its own CSP, which
      // must let the page reach the Supabase project.
      (selfServed ? ` --web-root ${dist} --connect-src ${STANDIN.url}` : ""),
    url: `${serverUrl(site)}/healthz`,
    reuseExistingServer: false,
    timeout: 60_000,
  };
  if (selfServed) return [server];
  return [
    server,
    {
      command: `${vite} preview --config ${viteConfig} --port ${site.page} --strictPort --host 127.0.0.1`,
      env: { E2E_SERVER_URL: serverUrl(site) },
      url: `${pageUrl(site)}/`,
      reuseExistingServer: false,
      timeout: 60_000,
    },
  ];
}

export default defineConfig({
  testDir: "./e2e/server",
  // Specs share servers and edit what they hold: one at a time.
  fullyParallel: false,
  workers: 1,
  forbidOnly: !!process.env.CI,
  retries: 0,
  reporter: process.env.CI ? [["list"], ["html", { open: "never" }]] : "list",
  use: {
    baseURL: pageUrl(MAIN),
    trace: "retain-on-failure",
    contextOptions: { reducedMotion: "reduce" },
    launchOptions: process.env.PW_CHROMIUM ? { executablePath: process.env.PW_CHROMIUM } : {},
  },
  projects: [{ name: "chromium", use: { ...devices["Desktop Chrome"] } }],
  webServer: [
    {
      command: `node e2e/server/supabase-standin.mjs ${STANDIN.port} ${SECRET_KEY}`,
      url: `${STANDIN.url}/health`,
      reuseExistingServer: false,
      timeout: 30_000,
    },
    devServer(FIXTURE, devProject(root, "data-fixture"), "data-fixture"),
    devServer(EMPTY, devProject(root, "data-empty"), "data-empty"),
    ...SITES.flatMap(hosted),
  ],
});
