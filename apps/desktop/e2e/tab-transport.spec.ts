/**
 * The transport survives a switch to another view (#1458).
 *
 * The Graph and Transcript tabs used to unmount the timeline, which holds
 * the mix players: playback stopped, Space did nothing there, and the
 * playhead was back at 0 on return. The timeline now stays mounted, hidden,
 * behind them. Run in real Chromium, with real media elements playing.
 */

import type { Page } from "@playwright/test";

import { fixturePath } from "./audio-fixtures";
import { nodeId, ok, projectWith, toneTrack } from "./backend";
import { expect, test } from "./fixtures";

const HEAD = nodeId(1);

/** The mix element that holds a file. */
function mix(page: Page): Promise<{ paused: boolean; time: number }> {
  return page.locator("[data-testid=timeline-mix-player] audio").evaluateAll((els) => {
    const a = (els as HTMLAudioElement[]).find((e) => e.src);
    return { paused: a ? a.paused : true, time: a ? a.currentTime : 0 };
  });
}

test("playback goes on behind the Transcript tab, and Space pauses it there", async ({ app }) => {
  await app.boot({
    ...projectWith([toneTrack()], HEAD),
    render_preview: ok(fixturePath("tone3s")),
  });
  const page = app.page;
  await expect(page.getByTestId("ruler")).toContainText("0:03");

  await page.getByTestId("play-pause-button").click();
  await expect.poll(async () => (await mix(page)).time).toBeGreaterThan(0.1);

  await page.getByTestId("tab-transcript").click();
  await expect(page.getByTestId("transcript-empty")).toBeVisible();
  await expect(page.getByTestId("timeline-root")).toBeHidden();
  // Nothing of it shows through: a lane sets its waveform's own
  // visibility, which an inherited `hidden` does not override.
  expect(
    await page.getByTestId("timeline-holder").evaluate((el) => getComputedStyle(el).opacity),
  ).toBe("0");
  const behind = (await mix(page)).time;
  await expect.poll(async () => (await mix(page)).time, { message: "still playing" }).toBeGreaterThan(behind + 0.2);
  expect((await mix(page)).paused).toBe(false);

  await page.keyboard.press("Space");
  await expect.poll(async () => (await mix(page)).paused, { message: "Space pauses from the Transcript tab" }).toBe(true);
  const stoppedAt = (await mix(page)).time;
  expect(stoppedAt).toBeGreaterThan(0.3);

  await page.getByTestId("tab-timeline").click();
  await expect(page.getByTestId("timeline-root")).toBeVisible();
  await expect(page.getByTestId("play-pause-button")).toHaveAccessibleName("Play");
  // Where it stopped, not back at 0.
  expect((await mix(page)).time).toBeCloseTo(stoppedAt, 1);
  const playhead = Number(await page.getByTestId("timeline-playhead").first().getAttribute("data-playhead-sec"));
  expect(playhead).toBeCloseTo(stoppedAt, 1);
});
