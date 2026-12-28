/**
 * Open audio on the web: the file input uploads the file into the open
 * project's store (`PUT /api/uploads/:name`, ADR 0013 §4), and the app loads
 * the stored copy (`batch_load`) as a track it can edit and render.
 */

import { expect, test } from "@playwright/test";

import { PROJECTS, pageUrl } from "./server";
import { newEmail, signInByEmail, toneWav } from "./signIn";

test.use({ baseURL: pageUrl(PROJECTS) });

test("a file opened in a new project is uploaded into its store and loads as a track", async ({
  page,
}, testInfo) => {
  const wav = toneWav(testInfo.outputDir, 2);
  await signInByEmail(page, newEmail("upload"), PROJECTS);
  await page.getByRole("button", { name: "New project…" }).first().click();
  await page.getByPlaceholder("Untitled project").fill("Tone");
  await page.getByRole("button", { name: "Create" }).click();
  await expect(page.getByRole("dialog")).toHaveCount(0);

  const chooser = page.waitForEvent("filechooser");
  const uploaded = page.waitForResponse((r) => r.url().includes("/api/uploads/tone.wav"));
  const loaded = page.waitForResponse((r) => r.url().endsWith("/api/cmd/batch_load"));
  await page.getByRole("button", { name: "Open Audio…" }).first().click();
  await (await chooser).setFiles(wav);
  expect((await uploaded).status()).toBe(201);
  const load = await loaded;
  expect(load.status(), await load.text()).toBe(200);
  await expect(page.getByText("NO HEAD")).toHaveCount(0);
});

// The server streams two uploads per person and refuses a third, so more
// files chosen at once used to load none of them (#1350).
test("more files than the server streams at once upload two at a time and load as one track each", async ({
  page,
}, testInfo) => {
  // Each a different length: the store keeps identical audio once, under one path.
  const wavs = ["one", "two", "three", "four"].map((n, i) => toneWav(testInfo.outputDir, i + 1, `${n}.wav`));
  await signInByEmail(page, newEmail("uploads"), PROJECTS);
  await page.getByRole("button", { name: "New project…" }).first().click();
  await page.getByPlaceholder("Untitled project").fill("Four tones");
  const opened = page.waitForResponse((r) => r.url().endsWith("/api/cmd/open_project"));
  await page.getByRole("button", { name: "Create" }).click();
  expect((await opened).status()).toBe(200);

  let running = 0;
  let most = 0;
  const statuses: number[] = [];
  page.on("request", (r) => {
    if (r.url().includes("/api/uploads/")) most = Math.max(most, (running += 1));
  });
  page.on("requestfinished", async (r) => {
    if (!r.url().includes("/api/uploads/")) return;
    running -= 1;
    statuses.push((await r.response())?.status() ?? 0);
  });
  const chooser = page.waitForEvent("filechooser");
  const loaded = page.waitForResponse((r) => r.url().endsWith("/api/cmd/batch_load"));
  await page.getByRole("button", { name: "Open Audio…" }).first().click();
  await (await chooser).setFiles(wavs);
  const load = await loaded;
  expect(load.status(), await load.text()).toBe(200);
  await expect(page.getByTestId("timeline-lane")).toHaveCount(4);
  await expect(page.getByTestId("timeline-lane-name")).toContainText(["one", "two", "three", "four"]);
  expect(statuses).toEqual([201, 201, 201, 201]);
  expect(most).toBeLessThanOrEqual(2);
});

// The store keeps identical audio once, so identical files come back on one
// stored path; each still names its own track (#1354).
test("identical files opened together each keep their own name", async ({ page }, testInfo) => {
  const wavs = ["kick", "snare", "hat"].map((n) => toneWav(testInfo.outputDir, 1, `${n}.wav`));
  await signInByEmail(page, newEmail("same"), PROJECTS);
  await page.getByRole("button", { name: "New project…" }).first().click();
  await page.getByPlaceholder("Untitled project").fill("Three of the same");
  const opened = page.waitForResponse((r) => r.url().endsWith("/api/cmd/open_project"));
  await page.getByRole("button", { name: "Create" }).click();
  expect((await opened).status()).toBe(200);

  const chooser = page.waitForEvent("filechooser");
  const loaded = page.waitForResponse((r) => r.url().endsWith("/api/cmd/batch_load"));
  await page.getByRole("button", { name: "Open Audio…" }).first().click();
  await (await chooser).setFiles(wavs);
  const load = await loaded;
  expect(load.status(), await load.text()).toBe(200);
  // The server did store them once, under one path: the case this test is about.
  const sent = JSON.parse(load.request().postData() ?? "{}") as { paths: string[]; names: string[] };
  expect(new Set(sent.paths).size).toBe(1);
  expect(sent.names).toEqual(["kick", "snare", "hat"]);
  await expect(page.getByTestId("timeline-lane")).toHaveCount(3);
  await expect(page.getByTestId("timeline-lane-name")).toHaveText(["kick", "snare", "hat"]);
});
