/**
 * The limit messages a person meets (#1194, ADR 0013 §7), each on a site
 * whose server is set to reach it: the page-wide notice the gate shows for
 * the transport's answers (`lib/serverNotices`).
 */

import { expect, test, type Page, type TestInfo } from "@playwright/test";

import { FULL_DISK, PROJECTS, QUOTA, RATE, pageUrl } from "./server";
import { readFileSync } from "node:fs";

import { newEmail, projectWithTrack, signInByEmail, toneWav } from "./signIn";

const notice = (page: import("@playwright/test").Page) => page.getByTestId("server-notice");

test("a person over their storage quota is refused a new project, with the storage notice", async ({ page }) => {
  await signInByEmail(page, newEmail("quota"), QUOTA);
  await expect(page.getByRole("button", { name: "Account", exact: true })).toBeVisible();
  const make = async (name: string) => {
    await page.getByRole("button", { name: "New project…" }).first().click();
    await page.getByPlaceholder("Untitled project").fill(name);
    const created = page.waitForResponse((r) => r.url().endsWith("/api/cmd/create_project"));
    await page.getByRole("button", { name: "Create" }).click();
    return (await created).status();
  };
  // The quota is one byte, so the key saved at sign-in already passes it.
  expect(await make("First")).toBe(507);
  await expect(notice(page)).toBeVisible();
  await expect(notice(page)).toContainText(/storage|space|full/i);
});

test("past the disk's high-water mark, a new person waits instead of getting an account", async ({ page }) => {
  await signInByEmail(page, newEmail("disk"), FULL_DISK, { key: false });
  await expect(page.getByRole("heading", { name: "You're on the waitlist" })).toBeVisible();
  await expect(page.getByRole("button", { name: "Account", exact: true })).toHaveCount(0);
});

test("a page that sends too much at once gets the rate notice, with the wait", async ({ page }) => {
  await signInByEmail(page, newEmail("rate"), RATE, { key: false });
  // The boot alone sends more than the site's burst of 4.
  await expect(notice(page)).toContainText("Too many requests at once");
  // The notice has its own row: the app's header starts below it, fully
  // visible, and the whole app still fits the window (#1355).
  const shown = await notice(page).boundingBox();
  const header = await page.locator("header").first().boundingBox();
  const status = await page.getByTestId("status-bar").boundingBox();
  expect(shown && header && status).toBeTruthy();
  expect(header!.y).toBeGreaterThanOrEqual(shown!.y + shown!.height - 1);
  expect(status!.y + status!.height).toBeLessThanOrEqual(page.viewportSize()!.height + 1);
  await expect(notice(page)).not.toContainText(/\b1 seconds\b/);
  // Said once: the key check waits the refusal out instead of a second,
  // red banner about the key (#1374).
  await page.waitForTimeout(3_000);
  await expect(page.getByTestId("keychain-error")).toHaveCount(0);
  const res = await page.request.post(`${pageUrl(RATE)}/api/cmd/get_graph`, {
    headers: { "Content-Type": "application/json" },
    data: {},
  });
  expect(res.status()).toBe(429);
  expect(Number(res.headers()["retry-after"])).toBeGreaterThan(0);
});

// A reload of many lanes can empty the per-user bucket, and a busy server
// answers lane draws 503 for a few seconds; a read waits that out instead
// of failing the lane (#1349). The refusals are the server's own answers,
// made here on cue, because a real bucket refills on the clock.
test("a lane outline refused for a moment waits as told and draws, with no notice", async ({ page }, testInfo) => {
  await projectWithTrack(page, PROJECTS, toneWav(testInfo.outputDir, 2), "retry");
  // The lane's outline is refused twice, by 429 and then 503, and let
  // through the third time.
  const refusals = [
    { status: 429, error: "too many requests; slow down and try again" },
    { status: 503, error: "the server is short of memory for audio right now; try again in a minute" },
  ];
  const tries: number[] = [];
  await page.route("**/api/cmd/get_lane_peaks", async (route) => {
    tries.push(Date.now());
    const next = refusals.shift();
    if (!next) return route.continue();
    return route.fulfill({
      status: next.status,
      headers: { "Content-Type": "application/json", "Retry-After": "1" },
      body: JSON.stringify({ error: next.error }),
    });
  });
  await page.reload();
  await expect.poll(() => tries.length, { timeout: 15_000 }).toBe(3);
  await expect(page.getByTestId("timeline-lane")).toHaveCount(1);
  await expect(page.getByTestId("timeline-lane-error")).toHaveCount(0);
  await expect(page.getByText("LOAD FAILED")).toHaveCount(0);
  await expect(notice(page)).toHaveCount(0);
  expect(refusals).toEqual([]);
  expect(tries).toHaveLength(3);
  // Each try went at least the second it was told to wait after the last.
  expect(tries[1] - tries[0]).toBeGreaterThanOrEqual(1000);
  expect(tries[2] - tries[1]).toBeGreaterThanOrEqual(1000);
});

// An edit the rate limit refused failed at once, and the person's change
// was lost (#1373). Now it waits as told and goes again, and an edit made
// while it waits goes after it. The refusal is the server's own answer,
// made here on cue, because a real bucket refills on the clock.
test("an edit refused for a moment lands, and the next edit lands after it", async ({ page }, testInfo) => {
  await projectWithTrack(page, PROJECTS, toneWav(testInfo.outputDir, 2), "write-retry");
  const sent: { at: number; muted: boolean; project: string }[] = [];
  let refuse = true;
  await page.route("**/api/cmd/set_track_muted", async (route) => {
    const request = route.request();
    sent.push({
      at: Date.now(),
      muted: (request.postDataJSON() as { muted: boolean }).muted,
      project: request.headers()["x-edytlab-project"],
    });
    if (!refuse) return route.continue();
    refuse = false;
    return route.fulfill({
      status: 429,
      headers: { "Content-Type": "application/json", "Retry-After": "1" },
      body: JSON.stringify({ error: "too many requests; slow down and try again" }),
    });
  });
  // Mute, then unmute while the mute still waits.
  await page.getByTestId("timeline-lane-mute").click();
  await expect.poll(() => sent.length).toBe(1);
  await page.getByTestId("timeline-lane-mute").click();
  await expect.poll(() => sent.length, { timeout: 15_000 }).toBe(3);
  expect(sent.map((s) => s.muted)).toEqual([true, true, false]);
  expect(sent[1].at - sent[0].at).toBeGreaterThanOrEqual(1000);
  // Every send went under the same project.
  expect(new Set(sent.map((s) => s.project)).size).toBe(1);
  const res = await page.request.post(`${pageUrl(PROJECTS)}/api/cmd/list_tracks`, {
    headers: { "Content-Type": "application/json", "X-Edytlab-Project": sent[0].project },
    data: {},
  });
  expect(res.status()).toBe(200);
  expect(((await res.json()) as { muted: boolean }[])[0].muted).toBe(false);
  await expect(notice(page)).toHaveCount(0);
  await expect(page.getByRole("alert")).toHaveCount(0);
});

// A 20-track project reopened used to send 63 commands, 42 of them lane
// outlines (each lane asked before the timeline was measured, then again),
// so a reload or two emptied the per-person allowance (120 at once, then 4
// a second) and parts of the page failed (#1349). Now one outline a lane,
// shared reads, and nothing the web refuses: two reopens in a row fit.
test("a 20-track project reopened twice in a row is never refused", async ({ page }, testInfo) => {
  test.setTimeout(150_000);
  await signInByEmail(page, newEmail("reopen"), PROJECTS);
  await expect(page.getByRole("button", { name: "Account", exact: true })).toBeVisible();
  await page.getByRole("button", { name: "New project…" }).first().click();
  await page.getByPlaceholder("Untitled project").fill("Twenty tones");
  const opened = page.waitForResponse((r) => r.url().endsWith("/api/cmd/open_project"));
  await page.getByRole("button", { name: "Create" }).click();
  const open = await opened;
  expect(open.status()).toBe(200);
  const project = (JSON.parse(open.request().postData() ?? "{}") as { path: string }).path;
  const headers = { "X-Edytlab-Project": project };
  const paths: string[] = [];
  const names: string[] = [];
  for (let i = 0; i < 20; i++) {
    const name = `t${String(i + 1).padStart(2, "0")}`;
    // Each a different length: the store keeps identical audio once.
    const res = await page.request.put(`${pageUrl(PROJECTS)}/api/uploads/${name}.wav`, {
      headers: { ...headers, "Content-Type": "audio/wav" },
      data: readFileSync(toneWav(testInfo.outputDir, 1 + i * 0.05, `${name}.wav`)),
    });
    expect(res.status(), `upload ${i}: ${await res.text()}`).toBe(201);
    paths.push(((await res.json()) as { path: string }).path);
    names.push(name);
  }
  const load = await page.request.post(`${pageUrl(PROJECTS)}/api/cmd/batch_load`, {
    headers: { ...headers, "Content-Type": "application/json" },
    data: { paths, names },
  });
  expect(load.status(), await load.text()).toBe(200);
  // The setup spent the allowance; let it fill again (120 at 4 a second).
  await page.waitForTimeout(31_000);

  const answers: { status: number; command: string; track?: number; reopen: number }[] = [];
  let reopen = 0;
  page.on("response", (r) => {
    const at = r.url().indexOf("/api/cmd/");
    if (at < 0) return;
    const command = r.url().slice(at + 9);
    const track =
      command === "get_lane_peaks"
        ? (JSON.parse(r.request().postData() ?? "{}") as { track: number }).track
        : undefined;
    answers.push({ status: r.status(), command, track, reopen });
  });
  const outlines = (n: number) => answers.filter((a) => a.command === "get_lane_peaks" && a.reopen === n);
  for (reopen = 1; reopen <= 2; reopen++) {
    await page.reload();
    await expect(page.getByTestId("timeline-lane")).toHaveCount(20);
    // Lanes ask as they come near the view (#1363): read down to the last.
    const body = page.getByTestId("timeline-body");
    for (let step = 0; step < 30; step++) {
      await body.evaluate((el) => (el.scrollTop += 400));
      await page.waitForTimeout(200);
    }
    const n = reopen;
    await expect.poll(() => new Set(outlines(n).map((a) => a.track)).size).toBe(20);
  }
  await page.waitForTimeout(2_000);
  expect(answers.filter((a) => a.status >= 300)).toEqual([]);
  // One outline a lane per reopen, never a second at a coarser step.
  expect(outlines(1)).toHaveLength(20);
  expect(outlines(2)).toHaveLength(20);
  await expect(page.getByTestId("timeline-lane-error")).toHaveCount(0);
  await expect(notice(page)).toHaveCount(0);
});

/** A signed-in page whose new project has `count` lanes, with the allowance full again. */
async function manyLanes(page: Page, testInfo: TestInfo, count: number) {
  await signInByEmail(page, newEmail("many"), PROJECTS);
  await expect(page.getByRole("button", { name: "Account", exact: true })).toBeVisible();
  await page.getByRole("button", { name: "New project…" }).first().click();
  await page.getByPlaceholder("Untitled project").fill("Many lanes");
  const opened = page.waitForResponse((r) => r.url().endsWith("/api/cmd/open_project"));
  await page.getByRole("button", { name: "Create" }).click();
  const open = await opened;
  expect(open.status()).toBe(200);
  const project = (JSON.parse(open.request().postData() ?? "{}") as { path: string }).path;
  const headers = { "X-Edytlab-Project": project };
  const up = await page.request.put(`${pageUrl(PROJECTS)}/api/uploads/tone.wav`, {
    headers: { ...headers, "Content-Type": "audio/wav" },
    data: readFileSync(toneWav(testInfo.outputDir, 1, "tone.wav")),
  });
  expect(up.status()).toBe(201);
  const { path } = (await up.json()) as { path: string };
  const load = await page.request.post(`${pageUrl(PROJECTS)}/api/cmd/batch_load`, {
    headers: { ...headers, "Content-Type": "application/json" },
    data: {
      paths: Array.from({ length: count }, () => path),
      names: Array.from({ length: count }, (_, i) => `lane ${i + 1}`),
    },
    timeout: 120_000,
  });
  // Past five seconds the server answers 202 and finishes it as a job.
  expect([200, 202], await load.text()).toContain(load.status());
  await expect
    .poll(
      async () => {
        const res = await page.request.post(`${pageUrl(PROJECTS)}/api/cmd/list_tracks`, {
          headers: { ...headers, "Content-Type": "application/json" },
          data: {},
        });
        return res.ok() ? ((await res.json()) as unknown[]).length : -1;
      },
      { timeout: 90_000, intervals: [2_000] },
    )
    .toBe(count);
  // The setup spent some of the allowance; let it fill again.
  await page.waitForTimeout(31_000);

  return { project, headers };
}

// Hundreds of lanes asked for every outline at open, past the per-person
// rate of 240 a minute, and the lanes past it failed (#1363). A lane asks
// once it is near the view; a fling through the list asks for none it only
// passed, and the lanes where the scroll stops draw.
test("a 250-track project asks only for the lanes near the view, and scrolling never runs past the rate", async ({
  page,
}, testInfo) => {
  test.setTimeout(150_000);
  const count = 250;
  await manyLanes(page, testInfo, count);

  const asks: { status: number; track: number }[] = [];
  const refused: string[] = [];
  page.on("response", (r) => {
    const at = r.url().indexOf("/api/cmd/");
    if (at < 0) return;
    const command = r.url().slice(at + 9);
    if (r.status() >= 300) refused.push(`${command} ${r.status()}`);
    if (command === "get_lane_peaks") {
      const { track } = JSON.parse(r.request().postData() ?? "{}") as { track: number };
      asks.push({ status: r.status(), track });
    }
  });
  await page.reload();
  await expect(page.getByTestId("timeline-lane")).toHaveCount(count);
  await expect.poll(() => asks.length).toBeGreaterThan(0);
  await page.waitForTimeout(2_000);
  const atOpen = asks.length;
  // The lanes on screen and a few either side, not all of them.
  expect(atOpen).toBeLessThan(20);
  expect(Math.max(...asks.map((a) => a.track))).toBeLessThan(20);

  // A fling to the bottom: every lane passes by, none stays.
  const body = page.getByTestId("timeline-body");
  for (let i = 1; i <= 20; i++) {
    await body.evaluate((el, f) => (el.scrollTop = el.scrollHeight * f), i / 20);
    await page.waitForTimeout(30);
  }
  await expect.poll(() => asks.some((a) => a.track === count - 1)).toBe(true);
  await page.waitForTimeout(2_000);
  const passed = asks.slice(atOpen).filter((a) => a.track < count - 30);
  expect(passed.length, "lanes the fling only passed").toBeLessThan(10);
  expect(asks.length).toBeLessThan(60);
  expect(refused).toEqual([]);
  await expect(page.getByTestId("timeline-lane-error")).toHaveCount(0);
});

// A steady scroll through hundreds of lanes asked for one outline after
// another until the person's own edit was refused, and a lane that ran out
// of tries stayed on "too many requests" (#1363). Outlines are paced to
// leave the person room, and the lanes where the scroll stops go first.
test("scrolling steadily through 250 lanes leaves room for the person's edit, and the lanes where it stops draw", async ({
  page,
}, testInfo) => {
  test.setTimeout(180_000);
  const count = 250;
  const { headers } = await manyLanes(page, testInfo, count);

  const asks: { status: number; track: number }[] = [];
  const refused: string[] = [];
  page.on("response", (r) => {
    const at = r.url().indexOf("/api/cmd/");
    if (at < 0) return;
    const command = r.url().slice(at + 9);
    if (r.status() >= 300) refused.push(`${command} ${r.status()}`);
    if (command === "get_lane_peaks") {
      const { track } = JSON.parse(r.request().postData() ?? "{}") as { track: number };
      asks.push({ status: r.status(), track });
    }
  });
  await page.reload();
  await expect(page.getByTestId("timeline-lane")).toHaveCount(count);
  const body = page.getByTestId("timeline-body");
  await body.hover();
  // A steady wheel to the bottom, 600 px every 150 ms; halfway the person
  // duplicates a track, as the lanes are still loading.
  let duplicate = 0;
  for (let step = 0; step < 100; step++) {
    await page.mouse.wheel(0, 600);
    await page.waitForTimeout(150);
    if (step === 50) {
      const res = await page.request.post(`${pageUrl(PROJECTS)}/api/cmd/duplicate_track`, {
        headers: { ...headers, "Content-Type": "application/json" },
        data: { track: 0 },
      });
      duplicate = res.status();
    }
  }
  expect(duplicate, "the person's edit while lanes load").toBe(200);
  // The last lanes, where the scroll stopped, draw first.
  await expect
    .poll(() => asks.some((a) => a.track === count - 1 && a.status === 200), { timeout: 15_000 })
    .toBe(true);
  await page.waitForTimeout(5_000);
  expect(refused).toEqual([]);
  await expect(page.getByTestId("timeline-lane-error")).toHaveCount(0);
});
