/**
 * What the project the person is in may not inherit from the one they
 * were in, and keys a focused control answered (#1455).
 *
 * A take records into the project open when it started, so New, Open and
 * Save As are off while one runs (the backend refuses them too). An arrow
 * key on a focused clip chip moves the clip, and only the clip: the window's
 * transport used to seek on the same key.
 */

import { fixturePath } from "./audio-fixtures";
import { nodeId, ok, projectWith, selecting, toneTrack } from "./backend";
import { expect, test } from "./fixtures";

const REFUSAL = "Stop the recording before opening another project or saving a copy.";

test("New, Open and Save As are off while a take records, and say why", async ({ app }) => {
  await app.boot({
    ...projectWith([toneTrack()], nodeId(1)),
    start_recording: ok("recording started"),
  });
  const page = app.page;
  const buttons = ["new-project-button", "open-project-button", "save-as-button"].map((id) =>
    page.getByTestId(id),
  );
  for (const b of buttons) await expect(b).toBeEnabled();

  await page.getByTestId("record-btn").click();
  await expect(page.getByTestId("record-btn")).toContainText("Stop");

  for (const b of buttons) {
    await expect(b).toBeDisabled();
    await expect(b).toHaveAttribute("title", REFUSAL);
  }
  await page.getByTestId("open-project-button").hover({ force: true });
  await page.screenshot({ path: test.info().outputPath("switch-off-while-recording.png") });
  expect(await app.requestsFor("open_project")).toEqual([]);
});

test("an arrow on a focused clip chip moves the clip, not the playhead", async ({ app }) => {
  await app.boot({
    ...projectWith([toneTrack()], nodeId(1)),
    ...selecting(),
    render_preview: ok(fixturePath("tone3s")),
    move_clip: ok(nodeId(2)),
  });
  const page = app.page;
  await expect(page.getByTestId("ruler")).toContainText("0:03");
  // The mix loads on the first play; play and pause to have it loaded.
  const play = page.getByTestId("play-pause-button");
  await play.click();
  await expect(play).toHaveAccessibleName("Pause");
  await play.click();
  await expect(play).toHaveAccessibleName("Play");
  await play.evaluate((el) => (el as HTMLButtonElement).blur());
  await page.keyboard.press("Home");

  await page.getByTestId("clip-chip-0").focus();
  await page.keyboard.press("ArrowRight");
  await expect.poll(async () => (await app.requestsFor("move_clip")).length).toBe(1);

  // The playhead is where it was: I starts the selection there.
  await page.getByTestId("clip-chip-0").evaluate((el) => (el as HTMLElement).blur());
  await page.keyboard.press("i");
  await expect(page.getByTestId("status-bar-selection")).toContainText("0:00.00 →");
});
