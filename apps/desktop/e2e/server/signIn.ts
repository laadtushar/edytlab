import { execFileSync } from "node:child_process";
import { randomBytes } from "node:crypto";
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";

import { expect, type APIRequestContext, type Page } from "@playwright/test";

import { MAIN, ROOT_ENV, STANDIN, pageUrl, type Site } from "./server";

/**
 * Signs `request` in as the dev user of a dev-mode server: `POST
 * /auth/dev-login` answers 204 and sets the session cookie.
 */
export async function signIn(request: APIRequestContext): Promise<void> {
  const res = await request.post("/auth/dev-login", {
    headers: { "Content-Type": "application/json" },
  });
  if (res.status() !== 204) throw new Error(`dev-login answered ${res.status()}`);
}

/**
 * Signs `page` in as a person does on a hosted site: the email field, the
 * link "emailed" by the Supabase stand-in, opened in the same browser. Ends
 * once the link is opened; what the page shows next is the spec's to check.
 */
export async function signInByEmail(
  page: Page,
  email: string,
  site: Site = MAIN,
  { key = true }: { key?: boolean } = {},
): Promise<void> {
  await page.goto(`${pageUrl(site)}/`);
  await page.getByLabel("Email").fill(email);
  await page.getByRole("button", { name: "Email me a sign-in link" }).click();
  await expect(page.getByRole("status")).toContainText(`We sent a sign-in link to ${email}`);
  const res = await page.request.get(`${STANDIN.url}/__test/link?email=${encodeURIComponent(email)}`);
  expect(res.status()).toBe(200);
  const { link } = (await res.json()) as { link: string };
  await page.goto(link);
  if (key) await enterKey(page);
}

/**
 * A new account has no API key, so the app opens its blocking first-run
 * settings; the person types one and saves, as they would. The key is a
 * placeholder: nothing in the suite calls a provider.
 */
export async function enterKey(page: Page): Promise<void> {
  const settings = page.getByRole("dialog", { name: "Settings" });
  await expect(settings.getByRole("heading", { name: "Welcome to edytlab" })).toBeVisible();
  await settings.getByLabel("Anthropic API key").fill("e2e-placeholder-key");
  const saved = page.waitForResponse((r) => r.url().endsWith("/api/cmd/save_provider_settings"));
  await settings.getByRole("button", { name: "Save & Continue" }).click();
  expect((await saved).status()).toBe(200);
  await expect(settings).toBeHidden();
}

/** An address no other test uses, so each test is a new person. */
export function newEmail(tag: string): string {
  return `${tag}-${Date.now()}-${randomBytes(4).toString("hex")}@e2e.test`;
}

/**
 * Puts the fixture project (one empty 10 s node labelled "start") in
 * `email`'s folder on `site`'s server before they first sign in, as a project
 * they made earlier. Answers its id and its head.
 */
export async function seedFixtureProject(
  request: APIRequestContext,
  email: string,
  name: string,
  site: Site = MAIN,
): Promise<{ id: string; head: string }> {
  const res = await request.post(`${STANDIN.url}/__test/user`, { data: { email } });
  const { id: user } = (await res.json()) as { id: string };
  const id = randomBytes(16).toString("hex");
  const dir = join(process.env[ROOT_ENV] ?? "", site.name, "u", user, "p", id);
  mkdirSync(dir, { recursive: true });
  const target = process.env.EDYTLAB_TARGET_DIR ?? "";
  const head = execFileSync(join(target, "examples/e2e_fixture"), [dir], { encoding: "utf8" }).trim();
  writeFileSync(join(dir, "project.json"), JSON.stringify({ name, created_at: new Date().toISOString() }));
  return { id, head };
}

/**
 * Gives `email` a day on `site` whose render time is all used, as the
 * server keeps it (`<root>/usage/<id>.json`, render time under
 * `render_time`), before they first sign in: the server reads a person's
 * day the first time it sees them. Rendering an hour takes the server
 * seconds, so a spec cannot use up a minute by rendering.
 */
export async function useUpRenderTime(request: APIRequestContext, email: string, site: Site, secs: number): Promise<void> {
  const res = await request.post(`${STANDIN.url}/__test/user`, { data: { email } });
  const { id: user } = (await res.json()) as { id: string };
  const dir = join(process.env[ROOT_ENV] ?? "", site.name, "usage");
  mkdirSync(dir, { recursive: true });
  const day = new Date().toISOString().slice(0, 10);
  writeFileSync(join(dir, `${user}.json`), JSON.stringify({ day, used: { render_time: secs } }));
}

/** Opens the person's project `name` from the in-page picker, as they would. */
export async function openProject(page: Page, name: string): Promise<void> {
  await page.getByRole("button", { name: "Open project…" }).first().click();
  const opened = page.waitForResponse((r) => r.url().endsWith("/api/cmd/open_project"));
  await page.getByRole("list", { name: "Your projects" }).getByRole("button", { name }).click();
  expect((await opened).status()).toBe(200);
}

/**
 * A new person with the fixture project, signed in and with it open: what a
 * spec about the editor starts from. Answers the project's id and head.
 */
export async function openFixture(page: Page, tag: string, site: Site): Promise<{ id: string; head: string }> {
  const email = newEmail(tag);
  const seeded = await seedFixtureProject(page.request, email, "Fixture", site);
  await signInByEmail(page, email, site);
  await openProject(page, "Fixture");
  return seeded;
}

/** A mono 440 Hz sine, `seconds` long, as 16-bit WAV in `dir`; answers its path. */
export function toneWav(dir: string, seconds: number, name = "tone.wav"): string {
  const rate = 44_100;
  const frames = Math.round(rate * seconds);
  const buf = Buffer.alloc(44 + frames * 2);
  buf.write("RIFF", 0);
  buf.writeUInt32LE(36 + frames * 2, 4);
  buf.write("WAVEfmt ", 8);
  buf.writeUInt32LE(16, 16);
  buf.writeUInt16LE(1, 20);
  buf.writeUInt16LE(1, 22);
  buf.writeUInt32LE(rate, 24);
  buf.writeUInt32LE(rate * 2, 28);
  buf.writeUInt16LE(2, 32);
  buf.writeUInt16LE(16, 34);
  buf.write("data", 36);
  buf.writeUInt32LE(frames * 2, 40);
  for (let i = 0; i < frames; i++) {
    buf.writeInt16LE(Math.round(8000 * Math.sin((2 * Math.PI * 440 * i) / rate)), 44 + i * 2);
  }
  mkdirSync(dir, { recursive: true });
  const path = join(dir, name);
  writeFileSync(path, buf);
  return path;
}

/**
 * A new person on `site` with a new project holding one track: `wav`,
 * opened through Open Audio (uploaded, then loaded). Ends once the lane is
 * drawn. `email` names a person prepared beforehand (`seedFixtureProject`,
 * `useUpRenderTime`); a new one by default.
 */
export async function projectWithTrack(
  page: Page,
  site: Site,
  wav: string,
  tag: string,
  email = newEmail(tag),
): Promise<void> {
  await signInByEmail(page, email, site);
  await page.getByRole("button", { name: "New project…" }).first().click();
  await page.getByPlaceholder("Untitled project").fill("Tone");
  // The picker closes before the new project's open answers; an upload
  // started before then is refused with "open a project first".
  const opened = page.waitForResponse((r) => r.url().endsWith("/api/cmd/open_project"));
  await page.getByRole("button", { name: "Create" }).click();
  expect((await opened).status()).toBe(200);
  await expect(page.getByRole("dialog")).toHaveCount(0);
  const chooser = page.waitForEvent("filechooser");
  const loaded = page.waitForResponse((r) => r.url().endsWith("/api/cmd/batch_load"));
  await page.getByRole("button", { name: "Open Audio…" }).first().click();
  await (await chooser).setFiles(wav);
  expect((await loaded).status()).toBe(200);
  await expect(page.getByTestId("timeline-lane")).toHaveCount(1);
}

/** POSTs a command from the page's own session; answers status and JSON body. */
export async function command(page: Page, name: string, data: object = {}): Promise<{ status: number; body: unknown }> {
  const res = await page.request.post(`/api/cmd/${name}`, { headers: { "Content-Type": "application/json" }, data });
  const text = await res.text();
  let body: unknown = text;
  try {
    body = JSON.parse(text);
  } catch {
    /* not JSON */
  }
  return { status: res.status(), body };
}
