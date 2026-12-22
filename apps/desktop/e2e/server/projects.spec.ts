/**
 * Projects as ids (ADR 0013 §2, #1187), through the in-page picker
 * (`ProjectPickerModal`): make one, find it again after a reload, and a
 * person's projects are theirs alone.
 */

import { expect, test } from "@playwright/test";

import { PROJECTS, pageUrl } from "./server";
import { newEmail, openProject, seedFixtureProject, signInByEmail } from "./signIn";

test.use({ baseURL: pageUrl(PROJECTS) });

test("a project made in the picker opens, and is listed by its name after a reload", async ({ page }) => {
  await signInByEmail(page, newEmail("projects"), PROJECTS);
  await page.getByRole("button", { name: "New project…" }).first().click();
  await page.getByPlaceholder("Untitled project").fill("First song");
  const created = page.waitForResponse((r) => r.url().endsWith("/api/cmd/create_project"));
  const opened = page.waitForResponse((r) => r.url().endsWith("/api/cmd/open_project"));
  await page.getByRole("button", { name: "Create" }).click();
  const { path: id } = (await (await created).json()) as { path: string };
  expect(id).toMatch(/^[0-9a-f]{32}$/);
  const open = await opened;
  expect(open.status()).toBe(200);
  expect(((await open.json()) as { path: string }).path).toBe(id);

  await page.reload();
  await page.getByRole("button", { name: "Open project…" }).first().click();
  await expect(page.getByRole("list", { name: "Your projects" })).toContainText("First song");
  await page.getByRole("button", { name: "Cancel" }).click();
  // Let the picker finish leaving before opening it again: reopening it
  // mid-exit can lose the dialog (#1306, seen on CI).
  // A CSS locator, because the leaving dialog is aria-hidden and so already
  // gone from getByRole while it is still mounted.
  await expect(page.locator('[role="dialog"]')).toHaveCount(0);
  await openProject(page, "First song");
});

test("one person's project is not in another's list, and its id opens nothing for them", async ({
  page,
  browser,
}) => {
  const owner = newEmail("owner");
  const { id } = await seedFixtureProject(page.request, owner, "Private", PROJECTS);
  await signInByEmail(page, owner, PROJECTS);
  await openProject(page, "Private");

  const other = await browser.newContext();
  const intruder = await other.newPage();
  await signInByEmail(intruder, newEmail("intruder"), PROJECTS);
  await intruder.getByRole("button", { name: "Open project…" }).first().click();
  await expect(intruder.getByText("You have no projects yet. Make one below.")).toBeVisible();
  const res = await intruder.request.post("/api/cmd/open_project", {
    headers: { "Content-Type": "application/json" },
    data: { path: id },
  });
  expect(res.status()).toBeGreaterThanOrEqual(400);
  expect(res.status()).toBeLessThan(500);
  await other.close();
});
