/**
 * A server restart while someone is signed in (#1352). The server keeps its
 * sessions in memory, so a restart ends every one; the browser still holds
 * its Supabase session. The page reloads, trades that session again, and
 * reopens the project the person was in: no new email link.
 *
 * This spec starts and stops its own `edytlab-server`, which serves the page
 * itself (`--web-root`) so one process is the whole site, on a data folder of
 * its own: the shared sites must keep running for the other specs.
 */

import { spawn, type ChildProcess } from "node:child_process";
import { mkdirSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

import { expect, test, type Page } from "@playwright/test";

import { ROOT_ENV, STANDIN, type Site } from "./server";
import { newEmail, openProject, projectWithTrack, seedFixtureProject, signInByEmail, toneWav } from "./signIn";

const RESTART: Site = { name: "restart", server: 5266, page: 5266, flags: "" };
const url = `http://127.0.0.1:${RESTART.server}`;
const dist = fileURLToPath(new URL("./.dist", import.meta.url));

function startServer(extra: string[] = []): ChildProcess {
  const root = process.env[ROOT_ENV] ?? "";
  const target = process.env.EDYTLAB_TARGET_DIR ?? "";
  mkdirSync(join(root, RESTART.name), { recursive: true });
  // The same command line the config gives its self-served site.
  return spawn(
    join(target, "edytlab-server"),
    [
      "--bind",
      `127.0.0.1:${RESTART.server}`,
      "--supabase-url",
      STANDIN.url,
      "--origin",
      url,
      "--data-root",
      join(root, RESTART.name),
      "--secrets-key-file",
      join(root, "keys/secrets.key"),
      "--supabase-secret-key-file",
      join(root, "keys/supabase.key"),
      "--web-root",
      dist,
      "--connect-src",
      STANDIN.url,
      // The data folder is a temporary one on the host's disk, which a
      // build machine may have mostly filled: that is not what this tests.
      "--disk-high-water",
      "99",
      ...extra,
    ],
    { stdio: "inherit" },
  );
}

async function healthy(page: Page): Promise<void> {
  await expect
    .poll(async () => (await page.request.get(`${url}/healthz`).catch(() => null))?.ok() ?? false, { timeout: 30_000 })
    .toBe(true);
}

async function stop(server: ChildProcess, signal: NodeJS.Signals = "SIGTERM"): Promise<void> {
  if (server.exitCode !== null) return;
  const exited = new Promise((resolve) => server.once("exit", resolve));
  server.kill(signal);
  await exited;
}

let server: ChildProcess | null = null;

test.afterEach(async () => {
  if (server) await stop(server);
  server = null;
});

test("after a server restart the page signs back in without an email and reopens the project", async ({
  page,
}, info) => {
  // Two server starts on top of a sign-in.
  test.slow();
  server = startServer();
  await healthy(page);
  const email = newEmail("restart");
  await seedFixtureProject(page.request, email, "Restart demo", RESTART);
  await signInByEmail(page, email, RESTART);
  await openProject(page, "Restart demo");
  await expect(page.getByRole("button", { name: "Account", exact: true })).toBeVisible();
  await page.screenshot({ path: info.outputPath("1-before-restart.png") });

  // Every server session ends with the process.
  await stop(server);
  server = startServer();
  await healthy(page);
  expect((await page.request.get(`${url}/api/account`)).status()).toBe(401);

  // The next thing the person does reaches the restarted server: its 401
  // makes the page reload, trade the Supabase session again, and reopen.
  const reloaded = page.waitForEvent("load");
  // The page may be refused an open while its first reads run, and tries again.
  const reopened = page.waitForResponse((r) => r.url().endsWith("/api/cmd/open_project") && r.ok());
  await page.getByRole("button", { name: "Open project…" }).first().click();
  await reloaded;
  await reopened;
  await expect(page.getByTestId("sign-in")).toHaveCount(0);
  await expect(page.getByTestId("render-error")).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Account", exact: true })).toBeVisible();
  expect((await page.request.get(`${url}/api/account`)).status()).toBe(200);
  await page.screenshot({ path: info.outputPath("2-after-restart.png") });
});

/**
 * The same restart under a page nobody touches. Its live stream is the only
 * thing that reaches the server: the browser's own retry gets a 401 and
 * gives up. The page must notice and come back by itself, so the person's
 * first edit after a deploy goes through instead of being refused.
 */
test("an idle page comes back by itself after a server restart, so the first edit goes through", async ({
  page,
}, info) => {
  test.slow();
  server = startServer();
  await healthy(page);
  await projectWithTrack(page, RESTART, toneWav(info.outputDir, 3), "restart-idle");
  await expect(page.getByTestId("timeline-lane-gain")).toBeVisible();

  // Refused commands once the page has come back. The view save the old
  // page sends as it unloads may still meet the ended session: the view was
  // saved as it changed, so that one costs nothing.
  const refused: string[] = [];
  let back = false;
  page.on("response", (r) => {
    if (back && r.url().includes("/api/cmd/") && r.status() === 401) refused.push(r.url());
  });
  const reloaded = page.waitForEvent("load", { timeout: 60_000 });
  const reopened = page.waitForResponse((r) => r.url().endsWith("/api/cmd/open_project") && r.ok(), {
    timeout: 60_000,
  });
  await stop(server);
  // Down for a few seconds, as during a deploy: the stream keeps trying.
  await page.waitForTimeout(4_000);
  server = startServer();
  await healthy(page);

  // No click, no key: the page reloads, signs back in and reopens on its own.
  await reloaded;
  back = true;
  await reopened;
  await expect(page.getByTestId("sign-in")).toHaveCount(0);
  await expect(page.getByTestId("render-error")).toHaveCount(0);

  // The person's first edit after the restart goes through.
  const gained = page.waitForResponse((r) => r.url().endsWith("/api/cmd/set_track_gain"));
  await page.getByTestId("timeline-lane-gain").focus();
  await page.keyboard.press("ArrowLeft");
  expect((await gained).status()).toBe(200);
  expect(refused).toEqual([]);
  await page.screenshot({ path: info.outputPath("3-idle-after-restart-first-edit.png") });
});

test("a tab whose idle workspace was evicted stops asking, and its first edit brings live updates back", async ({
  page,
  browser,
}, info) => {
  test.slow();
  // One workspace for the whole server, so a second person signing in
  // evicts the first person's idle one at once, as 15 idle minutes would.
  server = startServer(["--max-workspaces", "1"]);
  await healthy(page);
  await projectWithTrack(page, RESTART, toneWav(info.outputDir, 3), "evicted-idle");
  await expect(page.getByTestId("timeline-lane-gain")).toBeVisible();
  const asked: string[] = [];
  page.on("request", (r) => {
    const path = new URL(r.url()).pathname;
    if (path === "/api/account" || path === "/api/events") asked.push(path);
  });

  const other = await browser.newContext();
  const second = await other.newPage();
  await signInByEmail(second, newEmail("evicts"), RESTART);
  await second.getByRole("button", { name: "New project…" }).first().click();
  await second.getByPlaceholder("Untitled project").fill("Other");
  const opened = second.waitForResponse((r) => r.url().endsWith("/api/cmd/open_project"));
  await second.getByRole("button", { name: "Create" }).click();
  expect((await opened).status()).toBe(200);
  await other.close();

  // The first tab's stream is refused now (no workspace), while its account
  // answers 200: it asks once, then waits for the person, not every second.
  await page.waitForTimeout(15_000);
  expect(asked.filter((p) => p === "/api/account").length).toBeLessThanOrEqual(1);
  expect(asked.filter((p) => p === "/api/events").length).toBeLessThanOrEqual(3);

  // The person comes back: the first edit goes through, and opens the stream.
  const streamBack = page.waitForResponse((r) => new URL(r.url()).pathname === "/api/events" && r.status() === 200);
  const gained = page.waitForResponse((r) => r.url().endsWith("/api/cmd/set_track_gain"));
  await page.getByTestId("timeline-lane-gain").focus();
  await page.keyboard.press("ArrowLeft");
  expect((await gained).status()).toBe(200);
  await streamBack;
  await expect(page.getByTestId("server-notice")).toHaveCount(0);
  // Live updates are back: a render's result arrives over the stream.
  await expect(page.getByTestId("status-bar-mix-missing")).toBeVisible();
  await page.getByRole("button", { name: /preview/i }).first().click();
  await expect(page.getByTestId("status-bar-mix-missing")).toHaveCount(0, { timeout: 30_000 });
  await expect(page.getByTestId("render-error")).toHaveCount(0);
  await page.screenshot({ path: info.outputPath("5-evicted-tab-first-edit.png") });
});

test("a chat turn a crash cuts off comes back to the box with a note, and is not sent again", async ({ page }, info) => {
  test.slow();
  // The stand-in model (`--stand-in-model`) runs `/sleep <ms>` as a turn that
  // takes that long, so the crash lands mid-turn.
  server = startServer(["--stand-in-model"]);
  await healthy(page);
  await projectWithTrack(page, RESTART, toneWav(info.outputDir, 3), "restart-turn");
  const box = page.getByTestId("chat-form").locator("textarea");
  await box.fill("/sleep 20000");
  await box.press("Enter");
  await expect(page.getByTestId("thinking-indicator")).toBeVisible();

  const reloaded = page.waitForEvent("load", { timeout: 60_000 });
  // A crash, not a stop: nothing answers the open send.
  await stop(server, "SIGKILL");
  await page.waitForTimeout(2_000);
  let sent = 0;
  page.on("request", (r) => {
    if (r.url().endsWith("/api/cmd/send_message")) sent += 1;
  });
  server = startServer(["--stand-in-model"]);
  await healthy(page);
  await reloaded;

  await expect(page.getByTestId("chat-cut-off")).toContainText("The server restarted before your last message finished");
  await expect(box).toHaveValue("/sleep 20000");
  await expect(box).toBeEnabled();
  await expect(page.getByTestId("thinking-indicator")).toHaveCount(0);
  // The project is back too, as after any restart.
  await expect(page.getByTestId("timeline-lane")).toHaveCount(1, { timeout: 30_000 });
  await page.screenshot({ path: info.outputPath("4-turn-cut-off-by-crash.png") });
  // Given back, not sent: the turn may already have made edits.
  await page.waitForTimeout(2_000);
  expect(sent).toBe(0);

  // The person sends it again, and the next turn runs on the new server.
  await box.fill("hello again");
  const answered = page.waitForResponse((r) => r.url().endsWith("/api/cmd/send_message"));
  await box.press("Enter");
  expect((await answered).status()).toBe(200);
  await expect(page.getByTestId("message-bubble").filter({ hasText: /^echo: hello again$/ })).toBeVisible();
  await expect(page.getByTestId("chat-cut-off")).toHaveCount(0);
});
