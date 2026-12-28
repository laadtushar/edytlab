/**
 * The server's size limits (#1188): no edit makes a track longer than the
 * ceiling (`--max-track-minutes`), and decoded audio shares one memory
 * budget (`--audio-memory-mib`). Each refusal must be readable, change
 * nothing, and leave the project usable.
 */

import { existsSync, readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";

import { expect, test, type Page } from "@playwright/test";

import { AUDIO_BUDGET, TRACK_LIMIT, pageUrl } from "./server";
import { command, newEmail, projectWithTrack, signInByEmail, toneWav } from "./signIn";

async function graph(page: Page): Promise<string> {
  const res = await command(page, "get_graph");
  expect(res.status, JSON.stringify(res.body)).toBe(200);
  return JSON.stringify(res.body);
}

async function tracks(page: Page): Promise<unknown> {
  const res = await command(page, "list_tracks");
  expect(res.status).toBe(200);
  return res.body;
}

async function newProject(page: Page, name: string) {
  await page.getByRole("button", { name: "New project…" }).first().click();
  await page.getByPlaceholder("Untitled project").fill(name);
  const opened = page.waitForResponse((r) => r.url().endsWith("/api/cmd/open_project"));
  await page.getByRole("button", { name: "Create" }).click();
  expect((await opened).status()).toBe(200);
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await expect.poll(async () => (await command(page, "get_graph")).status).toBe(200);
}

async function openAudio(page: Page, file: string) {
  const uploaded = page.waitForResponse((r) => r.url().includes("/api/uploads/"));
  const chooser = page.waitForEvent("filechooser");
  await page.getByRole("button", { name: "Open Audio…" }).first().click();
  await (await chooser).setFiles(file);
  return uploaded;
}

/** Drags clip 0 far right on the clip strip and returns move_clip's answer. */
async function dragClipRight(page: Page) {
  const box = await page.getByTestId("clip-chip-0").boundingBox();
  if (!box) throw new Error("no clip chip");
  const moved = page.waitForResponse((r) => r.url().endsWith("/api/cmd/move_clip"));
  await page.mouse.move(box.x + 4, box.y + box.height / 2);
  await page.mouse.down();
  await page.mouse.move(box.x + 2000, box.y + box.height / 2, { steps: 8 });
  await page.mouse.up();
  return moved;
}

test.describe("on a server whose tracks stop at one minute", () => {
  test.use({ baseURL: pageUrl(TRACK_LIMIT) });

  test("an edit near the ceiling works; one past it is refused in words, changes nothing, and the project still edits", async ({ page }, testInfo) => {
    await projectWithTrack(page, TRACK_LIMIT, toneWav(testInfo.outputDir, 50), "ceiling");
    // Near: a nudge (1% of the track, 0.5 s) ends at 50.5 s, inside the minute.
    const chip = page.getByTestId("clip-chip-0");
    await chip.focus();
    const nudged = page.waitForResponse((r) => r.url().endsWith("/api/cmd/move_clip"));
    await chip.press("ArrowRight");
    expect((await nudged).status()).toBe(200);

    const before = await graph(page);
    const beforeTracks = await tracks(page);
    // Past: dragged to the strip's far end, the clip would end near three minutes.
    const answer = await dragClipRight(page);
    const text = await answer.text();
    console.log(`move past ceiling: ${answer.status()} ${text}`);
    expect(text).toMatch(/longest track this editor makes is 1 min 0 s/);
    await expect(page.getByText(/longest track this editor makes/)).toBeVisible();
    await page.screenshot({ path: testInfo.outputPath("refused-move.png") });
    // Nothing half-written: same history, same tracks.
    expect(await graph(page)).toBe(before);
    expect(await tracks(page)).toEqual(beforeTracks);
    // Still usable: a mute is kept.
    const muted = page.waitForResponse((r) => r.url().endsWith("/api/cmd/set_track_muted"));
    await page.getByTestId("timeline-lane-mute").click();
    expect((await muted).status()).toBe(200);
    // A refused edit is the caller's to fix, not a server fault.
    expect(answer.status()).toBe(422);
  });

  test("a file longer than the ceiling is refused at upload, in words, and nothing is added", async ({ page }, testInfo) => {
    await signInByEmail(page, newEmail("long-upload"), TRACK_LIMIT);
    await newProject(page, "Long");
    const empty = await graph(page);
    const up = await openAudio(page, toneWav(testInfo.outputDir, 75, "long.wav"));
    expect(up.status()).toBe(413);
    await expect(page.getByRole("alert")).toContainText(/1 min 15 s long; the longest track this editor works on is 1 min 0 s/);
    // The browser drops a large refused upload's body, so read the words directly.
    const direct = await page.request.put("/api/uploads/long2.wav", {
      headers: { "Content-Type": "audio/wav" },
      data: readFileSync(toneWav(testInfo.outputDir, 75, "long2.wav")),
    });
    const text = await direct.text();
    console.log(`75 s upload on a 1 min server: ${direct.status()} ${text}`);
    expect(direct.status(), text).toBe(413);
    expect(text).toMatch(/longest track this editor works on is 1 min 0 s/);
    await expect(page.getByTestId("timeline-lane")).toHaveCount(0);
    expect(await graph(page)).toBe(empty);
  });
});

test.describe("on a server with 8 MiB for decoded audio", () => {
  test.use({ baseURL: pageUrl(AUDIO_BUDGET) });

  test("an upload bigger than the whole audio budget is refused as too large, nothing is added, and a small one then loads", async ({ page }, testInfo) => {
    await signInByEmail(page, newEmail("budget"), AUDIO_BUDGET);
    await newProject(page, "Budget");
    const empty = await graph(page);

    // 60 s of 44.1 kHz mono: 5.3 MB of file and 10.6 MB of samples, more
    // than the server's whole 8 MiB, so no wait would make room (#1309):
    // 413 with the reason and no Retry-After, not 503 "try again".
    const big = await openAudio(page, toneWav(testInfo.outputDir, 60, "big.wav"));
    expect(big.status()).toBe(413);
    const direct = await page.request.put("/api/uploads/big2.wav", {
      headers: { "Content-Type": "audio/wav" },
      data: readFileSync(toneWav(testInfo.outputDir, 60, "big2.wav")),
    });
    const text = await direct.text();
    console.log(`budget upload: ${direct.status()} retry-after=${direct.headers()["retry-after"]} ${text}`);
    expect(direct.status(), text).toBe(413);
    expect(direct.headers()["retry-after"]).toBeUndefined();
    expect(text).toMatch(/more memory for audio than this server has in all/);
    expect(text).not.toMatch(/try again/i);
    await expect(page.getByRole("alert")).toContainText(/more memory for audio than this server has in all/);
    await page.screenshot({ path: testInfo.outputPath("budget-refused.png") });
    await expect(page.getByTestId("timeline-lane")).toHaveCount(0);
    expect(await graph(page)).toBe(empty);

    // The refused decodes gave their memory back: a small file now loads.
    const loaded = page.waitForResponse((r) => r.url().endsWith("/api/cmd/batch_load"));
    const small = await openAudio(page, toneWav(testInfo.outputDir, 5, "small.wav"));
    expect(small.status()).toBe(201);
    expect((await loaded).status()).toBe(200);
    await expect(page.getByTestId("timeline-lane")).toHaveCount(1);

    // Nothing of the refused files stayed behind: no staging left, and the
    // project holds only the small file's audio.
    const probe = await page.request.put("/api/uploads/probe.wav", {
      headers: { "Content-Type": "audio/wav" },
      data: readFileSync(toneWav(testInfo.outputDir, 1, "probe.wav")),
    });
    expect(probe.status(), await probe.text()).toBe(201);
    const path = ((await probe.json()) as { path: string }).path;
    const userDir = path.slice(0, path.indexOf("/p/"));
    const staging = join(userDir, "uploads");
    const left = existsSync(staging) ? readdirSync(staging) : [];
    console.log(`staging after: ${JSON.stringify(left)}`);
    expect(left).toEqual([]);
    const derived = readdirSync(path.slice(0, path.lastIndexOf("/")));
    console.log(`derived after: ${JSON.stringify(derived)}`);
    expect(derived.filter((n) => n.includes("big"))).toEqual([]);
  });

  test("two uploads at once on a tight budget: each is accepted or told to try again, and at least one is accepted", async ({ page }, testInfo) => {
    await signInByEmail(page, newEmail("budget-pair"), AUDIO_BUDGET);
    await newProject(page, "Pair");
    // 20 s each: 1.8 MB of file plus 3.5 MB of samples while decoding, so
    // one fits in 8 MiB and two only if they do not overlap.
    const file = readFileSync(toneWav(testInfo.outputDir, 20, "pair.wav"));
    const put = (n: number) =>
      page.request.put(`/api/uploads/pair${n}.wav`, { headers: { "Content-Type": "audio/wav" }, data: file });
    // Two, because a person may run two uploads at once (the third waits for a slot).
    const answers = await Promise.all([put(1), put(2)]);
    for (const a of answers)
      console.log(`pair upload: ${a.status()} ${JSON.stringify(a.headers())} ${(await a.text()).slice(0, 160)}`);
    // Whatever overlapped, every answer is either a success or a readable busy refusal.
    for (const a of answers) {
      expect([201, 503]).toContain(a.status());
      if (a.status() === 503) {
        expect(Number(a.headers()["retry-after"])).toBeGreaterThan(0);
        expect(await a.text()).toMatch(/try again/i);
      }
    }
    // Either one alone fits, so whichever was admitted first loads.
    expect(answers.some((a) => a.status() === 201)).toBe(true);
  });
});
