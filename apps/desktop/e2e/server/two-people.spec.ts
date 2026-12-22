/**
 * Two people signed in at once on one server with several workspaces
 * (#1186): neither sees the other's projects, files, live updates or usage,
 * and one person's rate limit leaves the other alone.
 */

import { expect, test, type Browser, type Page } from "@playwright/test";

import { SHARED, pageUrl } from "./server";
import { command, projectWithTrack, toneWav } from "./signIn";

test.use({ baseURL: pageUrl(SHARED) });

async function person(browser: Browser, dir: string, tag: string): Promise<Page> {
  const context = await browser.newContext({ baseURL: pageUrl(SHARED) });
  const page = await context.newPage();
  await projectWithTrack(page, SHARED, toneWav(dir, 2, `${tag}.wav`), tag);
  return page;
}

/** The open project's id and the stored file the page reads, from its own requests. */
async function openIdAndFile(page: Page): Promise<{ id: string; file: string }> {
  const recents = (await command(page, "list_recent_projects")).body as { path: string }[];
  const tracks = (await command(page, "list_tracks")).body as { clips?: { source_path?: string; path?: string }[]; path?: string }[];
  const file =
    tracks[0]?.clips?.[0]?.source_path ?? tracks[0]?.clips?.[0]?.path ?? tracks[0]?.path ?? "";
  return { id: recents[0].path, file };
}

test("two people at once keep their projects, files, live updates and usage apart", async ({ browser }, testInfo) => {
  const ann = await person(browser, testInfo.outputDir, "ann");
  const bob = await person(browser, testInfo.outputDir, "bob");
  const annProject = await openIdAndFile(ann);
  const bobProject = await openIdAndFile(bob);
  expect(annProject.id).not.toBe(bobProject.id);

  // Projects: each lists only their own, and the other's id opens nothing.
  const bobsList = (await command(bob, "list_recent_projects")).body as { path: string }[];
  expect(bobsList.map((p) => p.path)).not.toContain(annProject.id);
  const stolen = await command(bob, "open_project", { path: annProject.id });
  expect(stolen.status).toBeGreaterThanOrEqual(400);
  expect(stolen.status).toBeLessThan(500);

  // Files: Bob cannot read Ann's stored audio, by her project id or his own.
  expect(annProject.file, "Ann's track names its stored file").not.toBe("");
  for (const project of [annProject.id, bobProject.id]) {
    const res = await bob.request.get(
      `/api/file?project=${project}&p=${encodeURIComponent(annProject.file)}`,
    );
    expect.soft(res.status(), `as project ${project}`).toBeGreaterThanOrEqual(400);
  }

  // The control: Bob reads his own stored audio.
  const own = await bob.request.get(`/api/file?project=${bobProject.id}&p=${encodeURIComponent(bobProject.file)}`);
  expect(own.status()).toBe(200);

  // Live updates: Ann's label reaches Ann's page, not Bob's.
  const bobRereads: string[] = [];
  bob.on("request", (r) => r.url().endsWith("/api/cmd/list_markers") && bobRereads.push(r.url()));
  const annRereads = ann.waitForRequest((r) => r.url().endsWith("/api/cmd/list_markers"));
  expect((await command(ann, "add_marker", { time: 0.5, name: "ann's" })).status).toBe(200);
  await annRereads;
  await bob.waitForTimeout(1500);
  expect(bobRereads).toEqual([]);
  expect((await command(bob, "list_markers")).body).toEqual([]);

  // Usage: Ann's render is counted for Ann only.
  const rendered = ann.waitForResponse((r) => r.url().endsWith("/api/cmd/render_preview"));
  await ann.getByTestId("render-preview-button").click();
  expect((await rendered).status()).toBe(200);
  type Status = { usage: { render: { used: number } } };
  expect(((await command(ann, "workspace_status")).body as Status).usage.render.used).toBeGreaterThan(0);
  expect(((await command(bob, "workspace_status")).body as Status).usage.render.used).toBe(0);

  // Rate: Ann spends her burst; Bob is still answered.
  let limited = false;
  for (let i = 0; i < 200 && !limited; i++) {
    limited = (await command(ann, "list_markers")).status === 429;
  }
  expect(limited).toBe(true);
  expect((await command(bob, "list_markers")).status).toBe(200);

  await ann.context().close();
  await bob.context().close();
});
