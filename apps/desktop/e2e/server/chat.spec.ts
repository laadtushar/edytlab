/**
 * A whole chat turn on the real server. The server's agent talks to the
 * stand-in model (`--stand-in-model`, `crates/web-server/src/stand_in_model.rs`),
 * which does what the message says: `/tool <name> <json>` calls that tool
 * and reports `tool ok: …` or `tool refused: …`, and `/sleep <ms>` waits.
 * So everything after the model's answer is the server's own: the agent
 * loop, the tools, their limits, the history and the page's live updates.
 */

import { expect, test, type Page } from "@playwright/test";

import { CHAT, CHAT_BUDGET, CHAT_QUOTA, pageUrl } from "./server";
import { command, projectWithTrack, toneWav } from "./signIn";

/** Sends `text` from the chat box and waits for the server to take it. */
async function say(page: Page, text: string) {
  const sent = page.waitForResponse((r) => r.url().endsWith("/api/cmd/send_message"));
  const box = page.getByTestId("chat-form").locator("textarea");
  await box.fill(text);
  await box.press("Enter");
  expect((await sent).status()).toBe(200);
}

/** The newest reply in the chat once it matches `text`. */
function reply(page: Page, text: RegExp) {
  return page.getByTestId("message-bubble").filter({ hasText: text }).last();
}

async function nodes(page: Page): Promise<{ head: string; count: number }> {
  const res = await command(page, "get_graph");
  expect(res.status).toBe(200);
  const body = res.body as { head: string; nodes: unknown[] };
  return { head: body.head, count: body.nodes.length };
}

test.describe("on a server whose agent talks to the stand-in model", () => {
  test.use({ baseURL: pageUrl(CHAT) });

  test("a key saved before the project opened gives the project an agent, and its reply comes back", async ({ page }, testInfo) => {
    // `projectWithTrack` saves the key in the first-run settings, then makes
    // and opens the project: the order every new person meets.
    await projectWithTrack(page, CHAT, toneWav(testInfo.outputDir, 2), "chat-echo");
    await say(page, "hello there");
    await expect(reply(page, /^echo: hello there$/)).toBeVisible();
    await expect(page.getByTestId("chat-error")).toHaveCount(0);
  });

  test("an edit the agent makes is in the history and on the timeline without a reload", async ({ page }, testInfo) => {
    await projectWithTrack(page, CHAT, toneWav(testInfo.outputDir, 2), "chat-edit");
    await expect(page.getByTestId("ruler")).toContainText("0:02");
    const before = await nodes(page);
    await say(page, '/tool insert_silence {"track":0,"at":0,"duration":2}');
    const done = reply(page, /^tool ok: /);
    await expect(done).toBeVisible();
    const after = await nodes(page);
    expect(after.count).toBe(before.count + 1);
    expect(await done.innerText()).toContain(after.head);
    // The page heard of the new head and drew the longer track.
    await expect(page.getByTestId("ruler")).toContainText("0:04");
  });

  test("a second message while a turn runs is refused with 409, and the first turn still ends", async ({ page }, testInfo) => {
    await projectWithTrack(page, CHAT, toneWav(testInfo.outputDir, 2), "chat-busy");
    const box = page.getByTestId("chat-form").locator("textarea");
    await box.fill("/sleep 3000");
    await box.press("Enter");
    await expect.poll(async () => (await command(page, "send_message", { text: "again" })).status).toBe(409);
    const second = await command(page, "send_message", { text: "again" });
    expect(JSON.stringify(second.body)).toMatch(/a turn is already running/);
    await expect(reply(page, /^slept$/)).toBeVisible({ timeout: 10_000 });
    // Once it ends, the next message is taken.
    await say(page, "after");
    await expect(reply(page, /^echo: after$/)).toBeVisible();
  });
});

test.describe("on a server with 8 MiB for decoded audio", () => {
  test.use({ baseURL: pageUrl(CHAT_BUDGET) });

  test("a tool the budget can never hold is refused in words, changes nothing, and a lighter tool still runs", async ({ page }, testInfo) => {
    // 25 s: the upload fits in 8 MiB, but an edit holds its input and its
    // result at once, which never fits, so it is refused as too large rather
    // than busy (#1188, #1325, #1309).
    await projectWithTrack(page, CHAT_BUDGET, toneWav(testInfo.outputDir, 25), "chat-budget");
    const before = await nodes(page);
    await say(page, '/tool silence_region {"track":0,"start_sec":0,"end_sec":5}');
    await expect(reply(page, /^tool refused: this needs more memory for audio than this server has in all, so it cannot be done here/)).toBeVisible();
    expect(await nodes(page)).toEqual(before);
    await say(page, '/tool analyze_track {"track":0}');
    await expect(reply(page, /^tool ok: .*integrated loudness/)).toBeVisible();
  });
});

test.describe("on a server with 2 MB of storage", () => {
  test.use({ baseURL: pageUrl(CHAT_QUOTA) });

  test("an edit inside a turn that would pass the storage limit is refused and writes nothing", async ({ page }, testInfo) => {
    await projectWithTrack(page, CHAT_QUOTA, toneWav(testInfo.outputDir, 1), "chat-quota");
    const before = await nodes(page);
    // 50 s of silence is several MB of audio on disk.
    await say(page, '/tool insert_silence {"track":0,"at":0,"duration":50}');
    await expect(reply(page, /^tool refused: your storage is full/)).toBeVisible();
    expect(await nodes(page)).toEqual(before);
    // A small edit still fits.
    await say(page, '/tool insert_silence {"track":0,"at":0,"duration":1}');
    await expect(reply(page, /^tool ok: /)).toBeVisible();
  });
});

test.describe("after Save As", () => {
  test.use({ baseURL: pageUrl(CHAT) });

  test("the agent edits the copy the page is on, not the project it left", async ({ page }, testInfo) => {
    await projectWithTrack(page, CHAT, toneWav(testInfo.outputDir, 2), "chat-save-as");
    await page.getByTestId("save-as-button").click();
    await page.getByPlaceholder("Untitled project").fill("Copy");
    const answer = page.waitForResponse((r) => r.url().endsWith("/api/cmd/save_project_as"));
    await page.getByRole("button", { name: "Save copy" }).click();
    const saved = (await answer).status();
    expect(saved).toBe(200);
    await expect(page.getByRole("dialog")).toHaveCount(0);
    const before = await nodes(page);
    await say(page, '/tool insert_silence {"track":0,"at":0,"duration":1}');
    await expect(reply(page, /^tool ok: /)).toBeVisible();
    // The edit is in the copy's history, the one the page shows.
    const after = await nodes(page);
    expect(after.count).toBe(before.count + 1);
    await expect(page.getByTestId("ruler")).toContainText("0:03");
  });
});
