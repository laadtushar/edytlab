/**
 * Playback under the server's own Content-Security-Policy: the page served
 * by edytlab-server (`--web-root`), as deployed. The preview streams from
 * `/api/file` on the page's origin, so `media-src 'self' blob:` must let it
 * play, and nothing on the way may break a CSP directive.
 */

import { expect, test } from "@playwright/test";

import { SELF_SERVED, pageUrl } from "./server";
import { projectWithTrack, toneWav } from "./signIn";

test.use({ baseURL: pageUrl(SELF_SERVED) });

test("under the server's CSP, the preview renders and plays, with no directive broken", async ({ page }, testInfo) => {
  const violations: string[] = [];
  await page.addInitScript(() => {
    document.addEventListener("securitypolicyviolation", (e) => {
      console.error(`CSP violation: ${e.violatedDirective} ${e.blockedURI}`);
    });
  });
  page.on("console", (m) => {
    if (/Content.Security.Policy|CSP violation/i.test(m.text())) violations.push(m.text());
  });

  const first = await page.goto("/");
  expect(first?.headers()["content-security-policy"], "the server sends its CSP").toContain("media-src");
  await projectWithTrack(page, SELF_SERVED, toneWav(testInfo.outputDir, 4), "csp");

  const streamed = page.waitForResponse((r) => r.url().includes("/api/file") && r.url().includes("preview"));
  await page.getByTestId("play-pause-button").click();
  expect([200, 206]).toContain((await streamed).status());
  // Some <audio> on the page has moved past its start: it is playing.
  await expect
    .poll(
      () =>
        page.evaluate(() =>
          Math.max(0, ...[...document.querySelectorAll("audio")].map((a) => a.currentTime)),
        ),
      { timeout: 10_000 },
    )
    .toBeGreaterThan(0.2);
  expect(violations).toEqual([]);
});
