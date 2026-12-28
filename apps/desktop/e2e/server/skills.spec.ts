/**
 * A skill file that cannot be read (#1368): the Skills tab names it, with
 * why, apart from the skills, and deletes it; every answer from the real
 * server. The file is put in the person's skills folder before they sign in,
 * as a file edited by hand, or saved by an older version, would be.
 */

import { existsSync, mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";

import { expect, test } from "@playwright/test";

import { PROJECTS, ROOT_ENV, STANDIN, pageUrl } from "./server";
import { newEmail, signInByEmail } from "./signIn";

test.use({ baseURL: pageUrl(PROJECTS), deviceScaleFactor: 2 });

test("the Skills tab names a skill file it could not read, says why, and deletes it", async ({ page }, info) => {
  const email = newEmail("skills");
  const res = await page.request.post(`${STANDIN.url}/__test/user`, { data: { email } });
  const { id: user } = (await res.json()) as { id: string };
  const skills = join(process.env[ROOT_ENV] ?? "", PROJECTS.name, "u", user, "cfg", "skills");
  mkdirSync(skills, { recursive: true, mode: 0o700 });
  writeFileSync(join(skills, "my-notes.md"), "notes I typed with no frontmatter\n");
  writeFileSync(
    join(skills, "vocal-chain.md"),
    "---\ndescription: Vocal chain I like\ntrigger: keywords\nkeywords: [vocal]\n---\nCompress, then de-ess.\n",
  );

  await signInByEmail(page, email, PROJECTS);
  await page.getByTestId("open-settings-button").click();
  const settings = page.getByRole("dialog", { name: "Settings" });
  const listed = page.waitForResponse((r) => r.url().endsWith("/api/cmd/list_skills"));
  await settings.getByRole("tab", { name: "Skills" }).click();
  expect((await listed).status()).toBe(200);

  const row = settings.getByTestId("skills-unreadable-my-notes");
  await expect(row).toContainText("my-notes.md");
  await expect(row).toContainText("missing `---` frontmatter delimiters");
  // The good one is a skill to open; the broken one is not.
  await expect(settings.getByTestId("skills-row-vocal-chain")).toBeVisible();
  await expect(settings.getByTestId("skills-row-my-notes")).toHaveCount(0);
  // The reason never shows where the server keeps the file.
  await expect(row).not.toContainText(user);
  // The skills folder is on the server, so the page offers only Delete.
  await expect(settings.getByTestId("skills-unreadable")).toContainText("Delete it to clear it");
  await expect(settings.getByTestId("skills-unreadable")).not.toContainText("skills folder");
  await page.screenshot({ path: info.outputPath("1-skills-unreadable.png") });

  page.once("dialog", (d) => void d.accept());
  const deleted = page.waitForResponse((r) => r.url().endsWith("/api/cmd/delete_skill"));
  await row.getByRole("button", { name: "Delete my-notes.md" }).click();
  expect((await deleted).status()).toBe(200);
  await expect(settings.getByTestId("skills-unreadable")).toHaveCount(0);
  await expect(settings.getByTestId("skills-row-vocal-chain")).toBeVisible();
  expect(existsSync(join(skills, "my-notes.md"))).toBe(false);
  expect(existsSync(join(skills, "vocal-chain.md"))).toBe(true);
  await page.screenshot({ path: info.outputPath("2-skills-after-delete.png") });
});
