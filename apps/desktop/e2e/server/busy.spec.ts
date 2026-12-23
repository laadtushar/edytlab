/**
 * Save As, opening another project and deleting the open one need the
 * person's workspace to themselves (#1187), and the page's own requests are
 * often still in flight when they are asked for: its view save, an upload.
 * The server waits for a request that ends in a moment instead of refusing
 * it (#1336).
 */

import { request as httpRequest } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { expect, test, type Page, type TestInfo } from "@playwright/test";

import { PROJECTS, pageUrl } from "./server";
import {
  command,
  newEmail,
  openProject,
  seedFixtureProject,
  signInByEmail,
  toneWav,
} from "./signIn";

test.use({ baseURL: pageUrl(PROJECTS) });

const wav = toneWav(join(tmpdir(), "edytlab-e2e-busy"), 2);

/**
 * Puts `wav` through the person's upload route in two halves `pauseMs`
 * apart: the server holds the workspace for the whole upload, as it does
 * for any request in flight. Answers the upload's status once it ends.
 */
async function slowUpload(page: Page, pauseMs: number): Promise<number> {
  const { readFileSync } = await import("node:fs");
  const body = readFileSync(wav);
  const cookies = await page.context().cookies(pageUrl(PROJECTS));
  const url = new URL("/api/uploads/held.wav", pageUrl(PROJECTS));
  return new Promise((resolve, reject) => {
    const req = httpRequest(
      url,
      {
        method: "PUT",
        headers: {
          "Content-Length": body.length,
          "Content-Type": "application/octet-stream",
          Cookie: cookies.map((c) => `${c.name}=${c.value}`).join("; "),
        },
      },
      (res) => {
        res.resume();
        res.on("end", () => resolve(res.statusCode ?? 0));
      },
    );
    req.on("error", reject);
    const half = Math.floor(body.length / 2);
    req.write(body.subarray(0, half));
    setTimeout(() => req.end(body.subarray(half)), pauseMs);
  });
}

/** A screenshot for the PR, named by the step. */
async function shot(page: Page, info: TestInfo, name: string): Promise<void> {
  await page.screenshot({ path: info.outputPath(`${name}.png`) });
}

/** Signs a new person in with two seeded projects and "Song" open. */
async function twoProjects(
  page: Page,
  tag: string,
): Promise<{ song: string; spare: string }> {
  const email = newEmail(tag);
  const { id: song } = await seedFixtureProject(
    page.request,
    email,
    "Song",
    PROJECTS,
  );
  const { id: spare } = await seedFixtureProject(
    page.request,
    email,
    "Spare",
    PROJECTS,
  );
  await signInByEmail(page, email, PROJECTS);
  await openProject(page, "Song");
  await expect(page.getByRole("dialog")).toHaveCount(0);
  return { song, spare };
}

/** Save As from the header, as a person does: answers save_project_as's status. */
async function saveAs(page: Page, name: string): Promise<number> {
  await page.getByTestId("save-as-button").click();
  await page.getByPlaceholder("Untitled project").fill(name);
  const saved = page.waitForResponse((r) =>
    r.url().endsWith("/api/cmd/save_project_as"),
  );
  await page.getByRole("button", { name: "Save copy" }).click();
  return (await saved).status();
}

test("Save As right after an edit to the view is not refused (the page's own view save)", async ({
  page,
}, info) => {
  await twoProjects(page, "saveas-view");
  const statuses: number[] = [];
  for (let i = 1; i <= 5; i++) {
    // Zooming changes the view, so the page writes it, and Save As writes it again first.
    await page.keyboard.press("Equal");
    statuses.push(await saveAs(page, `Song copy ${i}`));
    await expect(page.getByRole("dialog")).toHaveCount(0);
  }
  await shot(page, info, "save-as-five-times");
  expect(statuses).toEqual([200, 200, 200, 200, 200]);
});

test("Save As waits for an upload in flight instead of refusing", async ({
  page,
}, info) => {
  await twoProjects(page, "saveas-upload");
  const upload = slowUpload(page, 600);
  await page.waitForTimeout(150);
  const status = await saveAs(page, "Song copy");
  await shot(page, info, "save-as-during-upload");
  expect(status).toBe(200);
  expect(await upload).toBe(201);
});

test("opening another project waits for an upload in flight instead of refusing", async ({
  page,
}, info) => {
  await twoProjects(page, "open-upload");
  const upload = slowUpload(page, 600);
  await page.waitForTimeout(150);
  await page.getByRole("button", { name: "Open project…" }).first().click();
  const opened = page.waitForResponse((r) =>
    r.url().endsWith("/api/cmd/open_project"),
  );
  await page
    .getByRole("list", { name: "Your projects" })
    .getByRole("button", { name: "Spare" })
    .click();
  const status = (await opened).status();
  await shot(page, info, "open-during-upload");
  expect(status).toBe(200);
  expect(await upload).toBe(201);
});

test("deleting the open project waits for an upload in flight instead of refusing", async ({
  page,
}, info) => {
  const { song } = await twoProjects(page, "delete-upload");
  const upload = slowUpload(page, 600);
  await page.waitForTimeout(150);
  const deleted = await command(page, "delete_project", { id: song });
  await page.getByRole("button", { name: "Open project…" }).first().click();
  await shot(page, info, "delete-during-upload");
  expect(deleted.status, JSON.stringify(deleted.body)).toBe(200);
  await expect(
    page.getByRole("list", { name: "Your projects" }),
  ).not.toContainText("Song");
  expect(await upload).toBe(201);
});

test("a request that outlasts the wait is still refused, with words about this project", async ({
  page,
}, info) => {
  await twoProjects(page, "saveas-long");
  const upload = slowUpload(page, 3_000);
  await page.waitForTimeout(150);
  const status = await saveAs(page, "Song copy");
  await shot(page, info, "save-as-during-long-upload");
  expect(status).toBe(409);
  await expect(
    page.getByText("still working on another request"),
  ).toBeVisible();
  expect(await upload).toBe(201);
});
