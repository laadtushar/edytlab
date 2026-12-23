/**
 * Sign-in, the waitlist and account deletion (ADR 0013 §9 row 10, #1194,
 * #1195), as a person meets them: the browser build's `SignInGate`, the
 * Supabase stand-in for the emailed link, and `edytlab-server` in hosted mode.
 */

import { existsSync } from "node:fs";
import { join } from "node:path";

import { expect, test, type Page } from "@playwright/test";

import { MAIN, ROOT_ENV, STANDIN, WAITLIST, pageUrl } from "./server";
import { command, newEmail, signInByEmail } from "./signIn";

const gate = (page: Page) => page.getByTestId("sign-in");
const accountButton = (page: Page) => page.getByRole("button", { name: "Account", exact: true });

/** The user id the stand-in gave `email` (it made them when the link was sent). */
async function userId(page: Page, email: string): Promise<string> {
  const res = await page.request.post(`${STANDIN.url}/__test/user`, { data: { email } });
  return ((await res.json()) as { id: string }).id;
}

test("a new person signs in with an emailed link, and stays signed in across a reload", async ({ page }) => {
  await signInByEmail(page, newEmail("signin"));
  await expect(gate(page)).toHaveCount(0);
  await expect(accountButton(page)).toBeVisible();
  // The server holds its own session (the cookie), and Supabase's is in storage.
  expect((await page.request.get("/api/account")).status()).toBe(200);
  await page.reload();
  await expect(accountButton(page)).toBeVisible();
  await expect(gate(page)).toHaveCount(0);
});

test("signing out ends the server's session too", async ({ page }) => {
  await signInByEmail(page, newEmail("signout"));
  await accountButton(page).click();
  await page.getByRole("menuitem", { name: "Sign out" }).click();
  await expect(page.getByRole("button", { name: "Email me a sign-in link" })).toBeVisible();
  expect((await page.request.get("/api/account")).status()).toBe(401);
});

test("a link opened a second time does not sign anyone in", async ({ page, browser }) => {
  const email = newEmail("reuse");
  await signInByEmail(page, email);
  await expect(accountButton(page)).toBeVisible();
  const res = await page.request.get(`${STANDIN.url}/__test/link?email=${encodeURIComponent(email)}`);
  const { link } = (await res.json()) as { link: string };
  // Another browser, with none of the first one's storage or cookies.
  const other = await browser.newContext();
  const stranger = await other.newPage();
  await stranger.goto(link);
  await expect(gate(stranger)).toBeVisible();
  await expect(accountButton(stranger)).toHaveCount(0);
  await other.close();
});

test("past the account cap, a new person waits on the waitlist and is let in by no one", async ({ browser }) => {
  // The waitlist site holds one account: the first person fills it.
  const first = await browser.newContext();
  const firstPage = await first.newPage();
  await signInByEmail(firstPage, newEmail("first"), WAITLIST);
  await expect(accountButton(firstPage)).toBeVisible();

  const second = await browser.newContext();
  const page = await second.newPage();
  await signInByEmail(page, newEmail("second"), WAITLIST, { key: false });
  await expect(page.getByRole("heading", { name: "You're on the waitlist" })).toBeVisible();
  await expect(page.getByText("edytlab is full for now")).toBeVisible();
  await expect(accountButton(page)).toHaveCount(0);
  // Asking again changes nothing while the cap holds, and commands stay closed.
  await page.getByRole("button", { name: "Check again" }).click();
  await expect(page.getByRole("heading", { name: "You're on the waitlist" })).toBeVisible();
  // Every command is closed to them (admission.rs: "every command answers 403"),
  // the ones the server answers itself as much as the registry's.
  for (const name of ["get_graph", "create_project", "list_recent_projects", "workspace_status"]) {
    const cmd = await page.request.post(`${pageUrl(WAITLIST)}/api/cmd/${name}`, {
      headers: { "Content-Type": "application/json" },
      data: name === "create_project" ? { name: "x" } : {},
    });
    expect(cmd.status(), name).toBe(403);
  }
  // The server says where they stand: first in line.
  const standing = await page.request.get(`${pageUrl(WAITLIST)}/api/account`);
  expect(await standing.json()).toEqual({ status: "waitlisted", position: 1 });
  await first.close();
  await second.close();
});

test("deleting the account removes its files and the Supabase user, then signs out", async ({ page }) => {
  const email = newEmail("delete");
  await signInByEmail(page, email);
  await expect(accountButton(page)).toBeVisible();
  // Something to delete: a project in the person's folder.
  await page.getByRole("button", { name: "New project…" }).first().click();
  await page.getByPlaceholder("Untitled project").fill("Doomed");
  await page.getByRole("button", { name: "Create" }).click();
  await expect(page.getByRole("dialog")).toHaveCount(0);
  const id = await userId(page, email);
  const folder = join(process.env[ROOT_ENV] ?? "", MAIN.name, "u", id);
  expect(existsSync(folder)).toBe(true);

  await accountButton(page).click();
  await page.getByRole("menuitem", { name: "Delete account…" }).click();
  const dialog = page.getByRole("dialog", { name: "Delete your account" });
  await expect(dialog.getByRole("button", { name: "Delete my account" })).toBeDisabled();
  await dialog.getByLabel("Type delete to confirm").fill("delete");
  await dialog.getByRole("button", { name: "Delete my account" }).click();

  await expect(page.getByRole("heading", { name: "Your account is deleted" })).toBeVisible();
  expect(existsSync(folder)).toBe(false);
  const deleted = (await (await page.request.get(`${STANDIN.url}/__test/deleted`)).json()) as { deleted: string[] };
  expect(deleted.deleted).toContain(id);
  expect((await page.request.get("/api/account")).status()).toBe(401);
});

test("after deleting the account, the same address signs up again to a new, empty account", async ({ page }) => {
  const email = newEmail("again");
  await signInByEmail(page, email);
  await page.getByRole("button", { name: "New project…" }).first().click();
  await page.getByPlaceholder("Untitled project").fill("Before");
  await page.getByRole("button", { name: "Create" }).click();
  await expect(page.getByRole("dialog")).toHaveCount(0);
  const before = await userId(page, email);
  await accountButton(page).click();
  await page.getByRole("menuitem", { name: "Delete account…" }).click();
  const dialog = page.getByRole("dialog", { name: "Delete your account" });
  await dialog.getByLabel("Type delete to confirm").fill("delete");
  await dialog.getByRole("button", { name: "Delete my account" }).click();
  await expect(page.getByRole("heading", { name: "Your account is deleted" })).toBeVisible();

  // The same address again: a new Supabase user, so a new account. Its saved
  // key went with the old one, so the first-run key screen shows again
  // (signInByEmail waits for it), and the old project is nowhere.
  await signInByEmail(page, email);
  await expect(accountButton(page)).toBeVisible();
  const after = await userId(page, email);
  expect(after).not.toBe(before);
  const account = await page.request.get("/api/account");
  expect(account.status()).toBe(200);
  expect(await account.json()).toEqual({ status: "active" });
  const projects = await command(page, "list_recent_projects");
  expect(projects.status).toBe(200);
  expect((projects.body as { name: string }[]).map((p) => p.name)).not.toContain("Before");
  // The old account stays deleted: its folder is not made again.
  expect(existsSync(join(process.env[ROOT_ENV] ?? "", MAIN.name, "u", before))).toBe(false);
});
