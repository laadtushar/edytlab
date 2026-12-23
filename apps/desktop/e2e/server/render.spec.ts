/**
 * Rendering on the server: the preview Play needs, an exported selection
 * downloaded from `/api/exports`, and the daily render limit's notice
 * (#1189, ADR 0013 §7).
 */

import { readFileSync } from "node:fs";

import { expect, test, type Page } from "@playwright/test";

import { PROJECTS, RENDER_LIMIT, pageUrl } from "./server";
import { projectWithTrack, toneWav } from "./signIn";

test.use({ baseURL: pageUrl(PROJECTS) });

async function renderPreview(page: Page): Promise<number> {
  const rendered = page.waitForResponse((r) => r.url().endsWith("/api/cmd/render_preview"));
  await page.getByTestId("render-preview-button").click();
  return (await rendered).status();
}

test("the preview renders on the server, and the page plays the server's file", async ({ page }, testInfo) => {
  await projectWithTrack(page, PROJECTS, toneWav(testInfo.outputDir, 2), "preview");
  const fetched = page.waitForResponse((r) => r.url().includes("/api/file") && r.url().includes("preview"));
  expect([200, 202]).toContain(await renderPreview(page));
  expect([200, 206]).toContain((await fetched).status());
  await expect(page.getByText("Preview not rendered", { exact: false })).toHaveCount(0);
});

test("an exported selection downloads as a WAV", async ({ page }, testInfo) => {
  await projectWithTrack(page, PROJECTS, toneWav(testInfo.outputDir, 2), "export");
  // Select the first half of the track by dragging over the lane.
  const lane = page.getByTestId("timeline-lane-surface");
  const box = await lane.boundingBox();
  if (!box) throw new Error("no lane");
  await page.mouse.move(box.x + 5, box.y + box.height / 2);
  await page.mouse.down();
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2, { steps: 5 });
  await page.mouse.up();
  const exported = page.waitForResponse((r) => r.url().endsWith("/api/cmd/render_range"));
  const download = page.waitForEvent("download");
  await page.getByTestId("export-selection-btn").click();
  const answer = await exported;
  expect(answer.status(), await answer.text()).toBe(200);
  const file = await (await download).path();
  expect(readFileSync(file).subarray(0, 4).toString()).toBe("RIFF");
});

test.describe("on a server with one rendered minute a day", () => {
  test.use({ baseURL: pageUrl(RENDER_LIMIT) });

  test("the render past the day's minutes is refused with the daily-limit notice", async ({ page }, testInfo) => {
    await projectWithTrack(page, RENDER_LIMIT, toneWav(testInfo.outputDir, 40), "daily");
    expect([200, 202]).toContain(await renderPreview(page));
    // 40 s of the 60 s budget spent. A render is charged its length before
    // it starts (#1215), so a second 40 s render is refused up front. An
    // audible edit (a gain change; a muted render is silent and costs
    // nothing) makes a new head whose preview needs a new render.
    const gained = page.waitForResponse((r) => r.url().endsWith("/api/cmd/set_track_gain"));
    await page.getByTestId("timeline-lane-gain").focus();
    await page.keyboard.press("ArrowLeft");
    expect((await gained).status()).toBe(200);
    expect(await renderPreview(page)).toBe(429);
    await expect(page.getByTestId("server-notice")).toBeVisible({ timeout: 15_000 });
    await expect(page.getByTestId("server-notice")).toContainText(/minute|limit|today/i);
    // Said once: the notice above the app, not again in a red banner below
    // it, from the preview or from Play.
    const said = page.getByText(/render limit reached for today/i);
    await page.waitForTimeout(1_000);
    await expect(said).toHaveCount(1);
    await page.getByTestId("play-pause-button").click();
    await page.waitForTimeout(2_000);
    await expect(said).toHaveCount(1);
    // Closed, the notice comes back with the next refusal, still once.
    await page.getByRole("button", { name: "Dismiss notice" }).click();
    await expect(said).toHaveCount(0);
    expect(await renderPreview(page)).toBe(429);
    await expect(page.getByTestId("server-notice")).toBeVisible();
    await page.waitForTimeout(1_000);
    await expect(said).toHaveCount(1);
  });
});
