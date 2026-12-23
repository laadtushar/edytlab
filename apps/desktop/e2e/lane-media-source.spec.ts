/**
 * A lane drawn from the backend's peaks gives its media element no source
 * (#1339).
 *
 * A lane is a picture: only the mix player plays. Since #1236 a lane draws
 * the backend's peaks and never fetches the file, but it still handed its
 * `<audio>` element the file's `asset://` address. WebKitGTK cannot play a
 * custom URI scheme (tauri-apps/tauri#3725, the reason the mix streams from
 * the loopback media server, #1220), so on Linux every lane's element ended
 * on MEDIA_ERR_SRC_NOT_SUPPORTED, WaveSurfer forwarded the error, and every
 * track showed "[object MediaError]" with the status bar at "load failed".
 *
 * Chromium plays the harness's file route, so it shows no error; what it can
 * show is the cause: whether a lane's element was given a source at all.
 * The elements are never in the document, so they are caught as they are
 * made.
 */

import { nodeId, ok, projectWith, toneTrack } from "./backend";
import { fixturePath } from "./audio-fixtures";
import { expect, test } from "./fixtures";

declare global {
  interface Window {
    __AUDIO__: HTMLAudioElement[];
  }
}

test("a lane drawn from peaks gives its audio element no source, and the status says ready", async ({ app }) => {
  await app.page.addInitScript(() => {
    window.__AUDIO__ = [];
    const make = document.createElement.bind(document);
    document.createElement = ((tag: string, options?: ElementCreationOptions) => {
      const el = make(tag, options);
      if (el instanceof HTMLAudioElement) window.__AUDIO__.push(el);
      return el;
    }) as typeof document.createElement;
  });
  await app.boot({
    ...projectWith([toneTrack()], nodeId(2)),
    render_preview: ok(fixturePath("tone3s")),
  });
  const page = app.page;
  await expect(page.getByTestId("ruler")).toContainText("0:03");
  await app.settle();

  // The lane's element is the one made not to load (Timeline.tsx); the
  // mix players load theirs, because they play.
  const lanes = await page.evaluate(() =>
    window.__AUDIO__
      .filter((el) => el.preload === "none")
      .map((el) => ({ src: el.getAttribute("src"), error: el.error?.code ?? 0 })),
  );
  expect(lanes).toEqual([{ src: null, error: 0 }]);
  await expect(page.getByTestId("status-bar-state")).toContainText(/ready/i);
  await expect(page.getByTestId("timeline-lane-error")).toHaveCount(0);
});
