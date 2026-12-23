/**
 * The limit messages a person meets (#1194, ADR 0013 §7), each on a site
 * whose server is set to reach it: the page-wide notice the gate shows for
 * the transport's answers (`lib/serverNotices`).
 */

import { expect, test } from "@playwright/test";

import { FULL_DISK, QUOTA, RATE, pageUrl } from "./server";
import { newEmail, signInByEmail } from "./signIn";

const notice = (page: import("@playwright/test").Page) => page.getByTestId("server-notice");

test("a person over their storage quota is refused a new project, with the storage notice", async ({ page }) => {
  await signInByEmail(page, newEmail("quota"), QUOTA);
  await expect(page.getByRole("button", { name: "Account", exact: true })).toBeVisible();
  const make = async (name: string) => {
    await page.getByRole("button", { name: "New project…" }).first().click();
    await page.getByPlaceholder("Untitled project").fill(name);
    const created = page.waitForResponse((r) => r.url().endsWith("/api/cmd/create_project"));
    await page.getByRole("button", { name: "Create" }).click();
    return (await created).status();
  };
  // The quota is one byte, so the key saved at sign-in already passes it.
  expect(await make("First")).toBe(507);
  await expect(notice(page)).toBeVisible();
  await expect(notice(page)).toContainText(/storage|space|full/i);
});

test("past the disk's high-water mark, a new person waits instead of getting an account", async ({ page }) => {
  await signInByEmail(page, newEmail("disk"), FULL_DISK, { key: false });
  await expect(page.getByRole("heading", { name: "You're on the waitlist" })).toBeVisible();
  await expect(page.getByRole("button", { name: "Account", exact: true })).toHaveCount(0);
});

test("a page that sends too much at once gets the rate notice, with the wait", async ({ page }) => {
  await signInByEmail(page, newEmail("rate"), RATE, { key: false });
  // The boot alone sends more than the site's burst of 4.
  await expect(notice(page)).toContainText("Too many requests at once");
  const res = await page.request.post(`${pageUrl(RATE)}/api/cmd/get_graph`, {
    headers: { "Content-Type": "application/json" },
    data: {},
  });
  expect(res.status()).toBe(429);
  expect(Number(res.headers()["retry-after"])).toBeGreaterThan(0);
});
