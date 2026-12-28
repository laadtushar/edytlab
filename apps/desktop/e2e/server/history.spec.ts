/**
 * The history a person meets in the browser, every answer from the real
 * server over the fixture project (one node, "start"), opened by id from
 * the in-page picker: the head on the status bar, the graph, and a rename
 * that the server keeps.
 */

import { expect, test, type Page } from "@playwright/test";

import { EDITOR, pageUrl } from "./server";
import { openFixture } from "./signIn";

test.use({ baseURL: pageUrl(EDITOR) });

/** The fixture's head in the graph. */
const bubble = (page: Page, head: string) =>
  page.locator(`[data-testid="graph-bubble"][data-node-id="${head}"]`);

test("the status bar shows the opened project's head", async ({ page }) => {
  const { head } = await openFixture(page, "head", EDITOR);
  await expect(page.getByText(`HEAD ${head.slice(0, 7)}`, { exact: false })).toBeVisible();
});

test("the graph draws the server's history", async ({ page }) => {
  const { head } = await openFixture(page, "graph", EDITOR);
  await page.getByRole("button", { name: "Graph", exact: true }).click();
  await expect(bubble(page, head)).toContainText("start");
});

test("a node renamed in the graph keeps its name after a reload", async ({ page }) => {
  const { head } = await openFixture(page, "rename", EDITOR);
  await page.getByRole("button", { name: "Graph", exact: true }).click();
  await bubble(page, head).click({ button: "right" });
  await page.getByTestId("graph-context-menu").getByText("Rename").click();
  const overlay = page.getByTestId("graph-rename-overlay");
  await overlay.locator("input").fill("first take");
  const renamed = page.waitForResponse((r) => r.url().endsWith("/api/cmd/rename_node"));
  await overlay.locator("input").press("Enter");
  expect((await renamed).status()).toBe(200);
  await expect(bubble(page, head)).toContainText("first take");

  // The server keeps the project open across the reload: no picker needed.
  await page.reload();
  await page.getByRole("button", { name: "Graph", exact: true }).click();
  await expect(bubble(page, head)).toContainText("first take");
});
