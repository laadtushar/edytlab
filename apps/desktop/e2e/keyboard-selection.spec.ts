/**
 * A selection made from the keyboard, and single-key shortcuts turned off
 * (#1456 items 3 and 4).
 *
 * Dragging on the timeline was the only way to select, so Export
 * selection, Punch in and Zoom to selection were out of reach without a
 * mouse. I and O set the start and end at the playhead. Keys with no Ctrl
 * or Cmd (L, I, O, 0, ?) can be turned off in the shortcuts overlay, for
 * speech input (WCAG 2.1.4); Ctrl/Cmd+/ still opens the overlay then.
 */

import { fixturePath, fixtureSeconds } from "./audio-fixtures";
import { nodeId, ok, projectWith, selecting, toneTrack } from "./backend";
import { expect, test, type App } from "./fixtures";

const SECONDS = fixtureSeconds("tone3s");

/**
 * A project with the 3-second tone and its mix rendered, so the playhead
 * can move: seeking lands on the mix player.
 */
async function loadTone(app: App, again = false): Promise<void> {
  const backend = {
    ...projectWith([toneTrack()], nodeId(1)),
    ...selecting(),
    render_preview: ok(fixturePath("tone3s")),
  };
  if (again) await app.restart(backend);
  else await app.boot(backend);
  await expect(app.page.getByTestId("ruler")).toContainText("0:03");
  // The mix loads on the first play; play and pause to have it loaded.
  const play = app.page.getByTestId("play-pause-button");
  await play.click();
  await expect(play).toHaveAccessibleName("Pause");
  await play.click();
  await expect(play).toHaveAccessibleName("Play");
  await play.evaluate((el) => (el as HTMLButtonElement).blur());
}

test("I and O select from the playhead, with no mouse", async ({ app }) => {
  await loadTone(app);
  const page = app.page;
  const status = page.getByTestId("status-bar-selection");

  await page.keyboard.press("Home");
  await page.keyboard.press("Shift+ArrowRight");
  await page.keyboard.press("i");
  // Nothing was selected, so the range runs to the end of the session.
  await expect(status).toContainText("0:01.00 → 0:03.00");

  await page.keyboard.press("Shift+ArrowRight");
  await page.keyboard.press("o");
  await expect(status).toContainText("0:01.00 → 0:02.00");
  await expect(page.getByTestId("timeline-selection-overlay").first()).toBeVisible();

  // The agent edits what the backend was told, not only what is drawn.
  await expect
    .poll(async () => {
      const sent = (await app.requestsFor("set_selection_context")) as {
        range: { start_sec: number; end_sec: number } | null;
      }[];
      return sent[sent.length - 1]?.range;
    })
    .toEqual({ start_sec: 1, end_sec: 2 });

  // A focused list takes letters for type-ahead: no shortcut fires there.
  // (The app's lists sit in dialogs and panels this spec does not open,
  // so one is put on the page; the window handler sees the same target.)
  await page.evaluate(() => {
    const list = document.createElement("select");
    list.dataset.testid = "probe-list";
    for (const name of ["Lead", "Bass"]) list.add(new Option(name));
    document.body.append(list);
  });
  await page.getByTestId("probe-list").focus();
  await page.keyboard.press("l");
  await page.keyboard.press("i");
  await expect(page.getByTestId("loop-btn")).toHaveAttribute("aria-pressed", "false");
  await expect(status).toContainText("0:01.00 → 0:02.00");
  await page.getByTestId("probe-list").evaluate((el) => el.remove());

  // A key with nowhere to go changes nothing: O at zero.
  await page.keyboard.press("Home");
  await page.keyboard.press("o");
  await expect(status).toContainText("0:01.00 → 0:02.00");
});

test("single-key shortcuts can be turned off, and stay off after a reload", async ({ app }) => {
  await loadTone(app);
  const page = app.page;
  const loop = page.getByTestId("loop-btn");

  await page.keyboard.press("l");
  await expect(loop).toHaveAttribute("aria-pressed", "true");
  await page.keyboard.press("l");
  await expect(loop).toHaveAttribute("aria-pressed", "false");

  await page.keyboard.press("?");
  const overlay = page.getByTestId("shortcuts-overlay");
  await expect(overlay).toBeVisible();
  const toggle = page.getByTestId("shortcuts-single-key-toggle");
  await expect(toggle).toBeChecked();
  await toggle.click();
  await expect(toggle).not.toBeChecked();
  await page.keyboard.press("Escape");
  await expect(overlay).toBeHidden();

  // Off: L, I and ? do nothing.
  await page.keyboard.press("l");
  await page.keyboard.press("i");
  await page.keyboard.press("?");
  await expect(loop).toHaveAttribute("aria-pressed", "false");
  await expect(page.getByTestId("status-bar-selection")).toHaveCount(0);
  await expect(overlay).toBeHidden();

  // Keys that are not characters still work.
  await page.keyboard.press("End");
  await expect
    .poll(async () => Number(await page.getByTestId("timeline-playhead").first().getAttribute("data-playhead-sec")))
    .toBeCloseTo(SECONDS, 1);

  // Kept on this machine: the page reloads with the same storage.
  await loadTone(app, true);
  await page.keyboard.press("l");
  await expect(loop).toHaveAttribute("aria-pressed", "false");

  // Ctrl+/ is the way back in, and turning them on brings L back.
  await page.keyboard.press("Control+/");
  await expect(overlay).toBeVisible();
  await page.getByTestId("shortcuts-single-key-toggle").click();
  await page.keyboard.press("Escape");
  await expect(overlay).toBeHidden();
  await page.keyboard.press("l");
  await expect(loop).toHaveAttribute("aria-pressed", "true");
});
