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
