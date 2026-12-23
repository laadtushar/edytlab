/**
 * The whole project as one ZIP (#1389): the header's Download button, on a
 * real server. Where the browser can write a picked file (Chromium's save
 * picker, stood in for here by a file in the page's private storage, since
 * a test cannot click a native dialog) the archive streams into it; without
 * one the browser's own download takes `GET /api/archive`. Either way what
 * arrives is a ZIP of the project folder that the desktop app opens.
 */

import { execFileSync } from "node:child_process";
import { get as httpGet, type IncomingMessage } from "node:http";
import { writeFileSync } from "node:fs";
import { join } from "node:path";

import { expect, test, type Page } from "@playwright/test";

import { PROJECTS, pageUrl } from "./server";
import { projectWithTrack, toneWav } from "./signIn";

test.use({ baseURL: pageUrl(PROJECTS) });

/** The entry names in the ZIP at `path`, read by Python's zipfile, which also checks every entry's CRC. */
function entriesOf(path: string): string[] {
  const out = execFileSync(
    "python3",
    [
      "-I",
      "-c",
      "import sys, zipfile; z = zipfile.ZipFile(sys.argv[1]); bad = z.testzip(); " +
        "assert bad is None, bad; print('\\n'.join(z.namelist()))",
      path,
    ],
    { encoding: "utf8" },
  );
  return out.trim().split("\n");
}

function expectAProject(names: string[]) {
  expect(names[0]).toBe("Tone/README.txt");
  expect(names).toContain("Tone/project.json");
  expect(names).toContain("Tone/.audiograph/head");
  expect(names.some((n) => n.startsWith("Tone/.audiograph/nodes/"))).toBe(true);
  // The uploaded tone, imported into the project's own audio.
  expect(names.some((n) => n.startsWith("Tone/.audiograph/derived/") && n.endsWith(".wav"))).toBe(true);
}

/** Stands a file in the page's private storage in for Chromium's save picker. */
async function pickerIntoPrivateStorage(page: Page) {
  await page.addInitScript(() => {
    const w = window as unknown as Record<string, unknown>;
    w.showSaveFilePicker = async (options: { suggestedName: string }) => {
      w.__offeredName = options.suggestedName;
      const root = await navigator.storage.getDirectory();
      return root.getFileHandle("download.zip", { create: true });
    };
  });
}

test("Download streams the project into the file the person picked", async ({ page }, testInfo) => {
  await pickerIntoPrivateStorage(page);
  await projectWithTrack(page, PROJECTS, toneWav(testInfo.outputDir, 2), "download-picked");
  const button = page.getByTestId("download-project-button");
  await expect(button).toBeVisible();
  await page.screenshot({ path: testInfo.outputPath("download-button.png") });

  const archive = page.waitForResponse((r) => r.url().endsWith("/api/archive"));
  await button.click();
  const answer = await archive;
  expect(answer.status()).toBe(200);
  expect(answer.headers()["content-type"]).toBe("application/zip");
  expect(answer.headers()["cache-control"]).toContain("no-store");

  // Written once the body has arrived; read it back out of the page.
  const bytes = await page.waitForFunction(async () => {
    const root = await navigator.storage.getDirectory();
    const file = await (await root.getFileHandle("download.zip")).getFile();
    if (file.size === 0) return null;
    const buf = new Uint8Array(await file.arrayBuffer());
    // The end-of-archive record is the last thing written.
    const tail = buf.slice(-22);
    if (!(tail[0] === 0x50 && tail[1] === 0x4b && tail[2] === 5 && tail[3] === 6)) return null;
    return Array.from(buf);
  });
  const path = join(testInfo.outputDir, "picked.zip");
  writeFileSync(path, Buffer.from((await bytes.jsonValue()) as number[]));
  expectAProject(entriesOf(path));
  expect(await page.evaluate(() => (window as unknown as Record<string, unknown>).__offeredName)).toBe("Tone.zip");
  await expect(page.getByTestId("render-error")).toHaveCount(0);
});

test("without a save picker the browser downloads the archive itself", async ({ page }, testInfo) => {
  await page.addInitScript(() => {
    delete (window as unknown as Record<string, unknown>).showSaveFilePicker;
  });
  await projectWithTrack(page, PROJECTS, toneWav(testInfo.outputDir, 2), "download-plain");
  const download = page.waitForEvent("download");
  await page.getByTestId("download-project-button").click();
  const file = await download;
  expect(file.suggestedFilename()).toBe("Tone.zip");
  const path = join(testInfo.outputDir, "plain.zip");
  await file.saveAs(path);
  expectAProject(entriesOf(path));
});

test("a second download while one runs is refused in words", async ({ page }, testInfo) => {
  await pickerIntoPrivateStorage(page);
  // 3 minutes of tone: an archive of about 16 MB, more than the sockets
  // between hold, so a first download that nobody reads stays running.
  await projectWithTrack(page, PROJECTS, toneWav(testInfo.outputDir, 180), "download-twice");
  const cookie = (await page.context().cookies())
    .map((c) => `${c.name}=${c.value}`)
    .join("; ");
  const held = await new Promise<IncomingMessage>((resolve, reject) => {
    const req = httpGet(
      `${pageUrl(PROJECTS)}/api/archive`,
      { headers: { cookie, "sec-fetch-site": "same-origin" } },
      (res) => {
        res.pause();
        resolve(res);
      },
    );
    req.on("error", reject);
  });
  try {
    expect(held.statusCode).toBe(200);
    const second = page.waitForResponse((r) => r.url().endsWith("/api/archive"));
    await page.getByTestId("download-project-button").click();
    expect((await second).status()).toBe(409);
    await expect(page.getByTestId("render-error")).toBeVisible();
    await page.screenshot({ path: testInfo.outputPath("download-refused.png") });
  } finally {
    held.destroy();
  }
});
