/**
 * Rendering on the server: the preview Play needs, an exported selection
 * downloaded from `/api/exports`, and the daily render limit's notice
 * (#1189, ADR 0013 §7).
 */

import { readFileSync } from "node:fs";

import { expect, test, type Page } from "@playwright/test";

import { PROJECTS, RENDER_LIMIT, pageUrl } from "./server";
import { command, newEmail, projectWithTrack, toneWav, useUpRenderTime } from "./signIn";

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

test.describe("on a server with one minute of render time a day", () => {
  test.use({ baseURL: pageUrl(RENDER_LIMIT) });

  test("with the day's render time used, a render is refused with the daily-limit notice", async ({ page }, testInfo) => {
    // Render time, not audio length, is charged (#1376), and a 2 s tone
    // renders in milliseconds, so the day is used up beforehand, as the
    // server would have kept it.
    const email = newEmail("daily");
    await useUpRenderTime(page.request, email, RENDER_LIMIT, 60);
    await projectWithTrack(page, RENDER_LIMIT, toneWav(testInfo.outputDir, 2), "daily", email);
    const refused = page.waitForResponse((r) => r.url().endsWith("/api/cmd/render_preview"));
    await page.getByTestId("render-preview-button").click();
    const answer = await refused;
    expect(answer.status()).toBe(429);
    const body = (await answer.json()) as { error: string; limit: string; resetsAt: string };
    expect(body.limit).toBe("render");
    expect(body.error).toBe("render limit reached for today: the 1 minute is used; it resets at midnight UTC");
    await expect(page.getByTestId("server-notice")).toBeVisible({ timeout: 15_000 });
    await expect(page.getByTestId("server-notice")).toContainText("the 1 minute is used");
    await testInfo.attach("render-time-used", { body: await page.screenshot(), contentType: "image/png" });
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

  test("with render time left, a render runs and is charged its time, not its length", async ({ page }, testInfo) => {
    const email = newEmail("charged");
    await useUpRenderTime(page.request, email, RENDER_LIMIT, 30);
    await projectWithTrack(page, RENDER_LIMIT, toneWav(testInfo.outputDir, 40), "charged", email);
    expect([200, 202]).toContain(await renderPreview(page));
    const status = await command(page, "workspace_status");
    expect(status.status).toBe(200);
    const render = (status.body as { usage: { render: { used: number } } }).usage.render;
    // 30 s used before; a 40 s render charged by length would be 70.
    expect(render.used).toBeGreaterThan(30);
    expect(render.used).toBeLessThan(40);
  });
});
