/**
 * Editing a loaded track in the browser, every answer from the real server:
 * lane controls, the track menu, and the clip strip (ADR 0013 §9 rows 1 and
 * 7). Each test starts from a new person's project with one uploaded tone.
 */

import { expect, test } from "@playwright/test";

import { PROJECTS, pageUrl } from "./server";
import { command, projectWithTrack, toneWav } from "./signIn";

test.use({ baseURL: pageUrl(PROJECTS) });

interface Track {
  name: string;
  muted: boolean;
  gain_db: number;
  clips?: unknown[];
}

const tracks = async (page: import("@playwright/test").Page) => {
  const { status, body } = await command(page, "list_tracks");
  expect(status).toBe(200);
  return body as Track[];
};

test("a loaded upload's track is named after the file the person chose", async ({ page }, testInfo) => {
  // The page passes each chosen file's name to batch_load (#1282, #1201), so
  // the track is not named after the stored copy's hash.
  await projectWithTrack(page, PROJECTS, toneWav(testInfo.outputDir, 2), "trackname");
  await expect(page.getByTestId("timeline-lane-name")).toContainText("tone");
});

test("muting a lane is kept by the server across a reload", async ({ page }, testInfo) => {
  await projectWithTrack(page, PROJECTS, toneWav(testInfo.outputDir, 2), "mute");
  const muted = page.waitForResponse((r) => r.url().endsWith("/api/cmd/set_track_muted"));
  await page.getByTestId("timeline-lane-mute").click();
  expect((await muted).status()).toBe(200);
  expect((await tracks(page))[0].muted).toBe(true);
  await page.reload();
  await expect(page.getByTestId("timeline-lane")).toHaveCount(1);
  expect((await tracks(page))[0].muted).toBe(true);
});

test("a track renamed from its menu keeps the name", async ({ page }, testInfo) => {
  await projectWithTrack(page, PROJECTS, toneWav(testInfo.outputDir, 2), "renametrack");
  await page.getByTestId("track-menu-btn-0").click();
  await page.getByTestId("track-rename-0").click();
  const renamed = page.waitForResponse((r) => r.url().endsWith("/api/cmd/rename_track"));
  await page.keyboard.press("ControlOrMeta+a");
  await page.keyboard.type("Lead");
  await page.keyboard.press("Enter");
  expect((await renamed).status()).toBe(200);
  await expect(page.getByTestId("timeline-lane-name")).toContainText("Lead");
  expect((await tracks(page))[0].name).toBe("Lead");
});

test("a duplicated track is a second lane, and removing it leaves one", async ({ page }, testInfo) => {
  await projectWithTrack(page, PROJECTS, toneWav(testInfo.outputDir, 2), "dup");
  await page.getByTestId("track-menu-btn-0").click();
  const duplicated = page.waitForResponse((r) => r.url().endsWith("/api/cmd/duplicate_track"));
  await page.getByTestId("track-duplicate-0").click();
  expect((await duplicated).status()).toBe(200);
  await expect(page.getByTestId("timeline-lane")).toHaveCount(2);
  await page.getByTestId("track-menu-btn-1").click();
  const removed = page.waitForResponse((r) => r.url().endsWith("/api/cmd/remove_track"));
  await page.getByTestId("track-remove-1").click();
  expect((await removed).status()).toBe(200);
  await expect(page.getByTestId("timeline-lane")).toHaveCount(1);
});

test("a clip nudged and then removed from the clip strip", async ({ page }, testInfo) => {
  await projectWithTrack(page, PROJECTS, toneWav(testInfo.outputDir, 2), "clip");
  const chip = page.getByTestId("clip-chip-0");
  await chip.focus();
  const moved = page.waitForResponse((r) => r.url().endsWith("/api/cmd/move_clip"));
  await page.keyboard.press("ArrowRight");
  expect((await moved).status()).toBe(200);
  const removed = page.waitForResponse((r) => r.url().endsWith("/api/cmd/remove_clip"));
  await page.getByTestId("clip-chip-0").focus();
  await page.keyboard.press("Delete");
  expect((await removed).status()).toBe(200);
  await expect(page.getByTestId("clip-chip-0")).toHaveCount(0);
});
