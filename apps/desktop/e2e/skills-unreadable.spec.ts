/**
 * A skill file the library could not read (#1368), on the desktop: the
 * Skills tab lists it apart from the skills, with the reason, and says to
 * fix it in the skills folder; a name `delete_skill` refuses gets no Delete. The answer is `list_skills`'s from the Rust
 * source: the readable skills, then one row per file that did not read,
 * with an empty description and trigger, `enabled: false` and the reason
 * in `unreadable`.
 */

import { ok, readyToLoad, settingsTabs } from "./backend";
import { expect, test } from "./fixtures";

test("the Skills tab names a hand-edited skill file it could not read, and why", async ({ app }, info) => {
  await app.boot({
    ...readyToLoad(),
    ...settingsTabs(),
    list_skills: ok([
      { name: "vocal-chain", description: "Vocal chain I like", trigger: "keywords: vocal", enabled: true },
      {
        name: "my-notes",
        description: "",
        trigger: "",
        enabled: false,
        unreadable: "missing `---` frontmatter delimiters",
      },
      {
        name: "old notes",
        description: "",
        trigger: "",
        enabled: false,
        unreadable: "missing `---` frontmatter delimiters",
      },
    ]),
  });
  const page = app.page;
  await expect(page.getByTestId("empty-state")).toBeVisible();
  await page.getByTestId("open-settings-button").click();
  const settings = page.getByRole("dialog", { name: "Settings" });
  await settings.getByRole("tab", { name: "Skills" }).click();

  const row = settings.getByTestId("skills-unreadable-my-notes");
  await expect(row).toContainText("my-notes.md");
  await expect(row).toContainText("missing `---` frontmatter delimiters");
  await expect(row.getByRole("button", { name: "Delete my-notes.md" })).toBeVisible();
  await expect(settings.getByTestId("skills-unreadable")).toContainText("Fix the file in your skills folder");
  await expect(settings.getByTestId("skills-row-vocal-chain")).toBeVisible();
  await expect(settings.getByTestId("skills-row-my-notes")).toHaveCount(0);
  // A stem delete_skill refuses (a space) gets no Delete, and says why.
  const spaced = settings.getByTestId("skills-unreadable-old notes");
  await expect(spaced).toContainText("old notes.md");
  await expect(spaced.getByRole("button")).toHaveCount(0);
  await expect(spaced).toContainText("rename or remove it in the skills folder");
  await page.screenshot({ path: info.outputPath("desktop-skills-unreadable.png") });
});
