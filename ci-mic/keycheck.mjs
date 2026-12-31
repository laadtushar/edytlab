// Does the Settings form on Windows keep a key that is typed into it? (31 Dec: the rig's
// WebDriver typing left the key field empty in three runs.) Throwaway, made-up key only.
//
// On a first launch, through the welcome form: pick Anthropic, type the stand-in's address
// and a made-up key with OS keystrokes (SendKeys, as a keyboard sends them), read the fields
// back over time, Save, then check the key reached the keychain (has_api_key_for), reopen
// Settings, restart the app, and send one chat to the free stand-in.
//
//   APP=... OUT=... STANDIN_URL=http://127.0.0.1:8799 BUILD_TAG=... node keycheck.mjs
import { execFileSync } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { Driver, K } from "./webdriver.mjs";

const APP = process.env.APP;
const OUT = process.env.OUT;
const S = process.env.STANDIN_URL;
const KEY = "sk-ant-standin-not-a-key";
mkdirSync(OUT, { recursive: true });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const res = { build: process.env.BUILD_TAG, notes: [], checks: {} };
const save = () => writeFileSync(join(OUT, "keycheck.json"), JSON.stringify(res, null, 1));
const note = (t) => { console.log(t); res.notes.push(t); save(); };
const check = (n, ok, detail) => { res.checks[n] = { pass: !!ok, detail }; note(`${ok ? "PASS" : "FAIL"} ${n}: ${detail}`); };
let shotN = 0;
let d;
const shot = async (label) => { try { await d.screenshot(join(OUT, `k${String(++shotN).padStart(2, "0")}-${label.replace(/[^a-z0-9]+/gi, "-").toLowerCase()}.png`)); } catch (e) { note(`screenshot failed: ${e}`); } };
// OS-level keystrokes into whatever has keyboard focus. SendKeys treats + ^ % ~ ( ) { } [ ] as codes: escape them.
const osType = (text) => {
  const esc = text.replace(/[+^%~(){}[\]]/g, (c) => `{${c}}`).replace(/'/g, "''");
  execFileSync("powershell", ["-NoProfile", "-Command", `Add-Type -AssemblyName System.Windows.Forms; [System.Windows.Forms.SendKeys]::SendWait('${esc}')`]);
};
const osSelectAll = () => execFileSync("powershell", ["-NoProfile", "-Command", "Add-Type -AssemblyName System.Windows.Forms; [System.Windows.Forms.SendKeys]::SendWait('^a')"]);
const val = (id) => d.exec((sel) => { const all = [...document.querySelectorAll(sel)]; return all.map((e) => ({ len: e.value.length, focused: document.activeElement === e, visible: e.offsetParent !== null })); }, `[data-testid='${id}']`);
const dialogText = () => d.exec(() => [...document.querySelectorAll("[data-testid='settings']")].map((e) => e.innerText.replace(/\s+/g, " ").slice(0, 900)));
const focusField = async (id) => {
  await d.click(`[data-testid='${id}']`);
  await sleep(300);
  const f = await d.exec((sel) => document.activeElement === document.querySelector(sel), `[data-testid='${id}']`);
  note(`${id} focused after click: ${f}`);
  return f;
};

async function main() {
  d = await Driver.start({ application: APP });
  await d.waitFor("[data-testid='status-bar']", { timeout: 60000 });
  await sleep(3000);
  note(`app version: ${JSON.stringify(await d.invoke("plugin:app|version").catch((e) => String(e)))}`);
  const welcome = (await d.count("[data-testid='settings']")) > 0;
  note(`welcome open at launch: ${welcome}; settings forms in the page: ${await d.count("[data-testid='settings']")}`);
  const heading = () => d.exec(() => [...document.querySelectorAll("[data-testid='settings'] h2")].map((h) => h.innerText.trim()));
  if (process.env.SCENARIO === "switch") {
    // The rig's path: Ollama (keyless) at the welcome, then Settings > Anthropic later.
    await d.click("[data-testid='settings-provider-ollama']");
    await d.until(async () => (await d.count("[data-testid='settings']")) === 0, { label: "welcome to close" });
    await sleep(1500);
    await d.click("[data-testid='open-settings-button']");
    await d.waitFor("[data-testid='settings']");
    await sleep(1000);
    note(`Settings opened over Ollama: headings ${JSON.stringify(await heading())}`);
  } else if (!welcome) { await d.click("[data-testid='open-settings-button']"); await d.waitFor("[data-testid='settings']"); }
  await shot("welcome");
  note(`active provider before: ${JSON.stringify(await d.invoke("get_active_provider").catch((e) => String(e)))}; has key: ${JSON.stringify(await d.invoke("has_api_key_for", { provider: "anthropic" }).catch((e) => String(e)))}`);
  await d.click("[data-testid='settings-provider-anthropic']");
  for (const t of [200, 1500]) { await sleep(t === 200 ? 200 : 1300); note(`${t} ms after picking Anthropic: headings ${JSON.stringify(await heading())}; forms ${await d.count("[data-testid='settings']")}`); }
  await shot("picked-anthropic");

  // Base URL first (an address change may refetch the model list), then the key: both by OS keystrokes.
  await focusField("settings-base-url-input");
  osSelectAll(); osType(S);
  await sleep(1500);
  note(`base URL field after typing: ${JSON.stringify(await val("settings-base-url-input"))}; headings ${JSON.stringify(await heading())}`);
  if (!(await val("settings-base-url-input")).some((v) => v.visible && v.len === S.length)) {
    // OS keystrokes do not reach the webview on this runner (31 Dec run 52912510370): WebDriver's key events instead.
    await d.exec((sel) => { const el = document.querySelector(sel); el.focus(); el.select(); }, "[data-testid='settings-base-url-input']");
    await d.type("[data-testid='settings-base-url-input']", S);
    await sleep(800);
    note(`base URL field after WebDriver typing: ${JSON.stringify(await val("settings-base-url-input"))}`);
  }
  await focusField("settings-key-input");
  osType(KEY);
  for (const t of [0, 1000, 3000, 6000]) {
    await sleep(t === 0 ? 200 : t - (t === 1000 ? 200 : t === 3000 ? 1000 : 3000));
    note(`key field ${t} ms after typing: ${JSON.stringify(await val("settings-key-input"))}; headings ${JSON.stringify(await heading())}`);
  }
  await shot("typed");
  const keyKept = (await val("settings-key-input")).some((v) => v.visible && v.len === KEY.length);
  check("typed-key-stays-in-field", keyKept, `field holds ${KEY.length} chars 6 s after typing: ${keyKept}`);
  if (!keyKept) {
    // Second way in, to tell typing from re-rendering: WebDriver's own key events.
    await d.type("[data-testid='settings-key-input']", KEY);
    await sleep(2000);
    note(`key field after WebDriver typing: ${JSON.stringify(await val("settings-key-input"))}`);
  }

  await d.click("[data-testid='settings-save-button']");
  let after = null;
  for (let i = 0; i < 20; i++) {
    await sleep(1000);
    after = { forms: await d.count("[data-testid='settings']"), err: (await d.count("[data-testid='settings-save-error']")) ? await d.text("[data-testid='settings-save-error']") : null, cont: await d.count("[data-testid='settings-continue-button']") };
    if (after.forms === 0 || after.err || after.cont) break;
  }
  note(`after Save: ${JSON.stringify(after)}; text: ${JSON.stringify(await dialogText())}`);
  await shot("after-save");
  if (after?.cont) { await d.click("[data-testid='settings-continue-button']"); await sleep(1500); }
  const has = await d.invoke("has_api_key_for", { provider: "anthropic" }).catch((e) => String(e));
  const persist = await d.invoke("get_keychain_persistence").catch((e) => String(e));
  note(`has_api_key_for anthropic: ${JSON.stringify(has)}; keychain persistence: ${JSON.stringify(persist)}; active: ${JSON.stringify(await d.invoke("get_active_provider").catch((e) => String(e)))}; base URL: ${JSON.stringify(await d.invoke("get_base_url_for", { provider: "anthropic" }).catch((e) => String(e)))}`);
  check("save-keeps-key", has === true && (await d.count("[data-testid='settings']")) === 0, `key in keychain: ${has}; welcome closed: ${(await d.count("[data-testid='settings']")) === 0}`);

  // Reopen Settings: the form should show the key as saved.
  if ((await d.count("[data-testid='settings']")) === 0) {
    await d.click("[data-testid='open-settings-button']");
    await d.waitFor("[data-testid='settings']");
    await sleep(1500);
    note(`reopened Settings text: ${JSON.stringify(await dialogText())}`);
    await shot("settings-reopened");
    await d.exec(() => { const b = [...document.querySelectorAll("[data-testid='settings'] button")].find((x) => /close/i.test(x.getAttribute("aria-label") || "")); b && b.click(); });
    await sleep(800);
  }

  // Restart the app: the key must still be there and the welcome must not come back.
  await d.quit().catch(() => {});
  try { execFileSync("taskkill", ["/F", "/IM", "edytlab-desktop.exe"], { stdio: "ignore" }); } catch {}
  await sleep(3000);
  d = await Driver.start({ application: APP });
  await d.waitFor("[data-testid='status-bar']", { timeout: 60000 });
  await sleep(3000);
  const welcomeAgain = (await d.count("[data-testid='settings']")) > 0;
  const has2 = await d.invoke("has_api_key_for", { provider: "anthropic" }).catch((e) => String(e));
  await shot("after-restart");
  check("key-survives-restart", has2 === true && !welcomeAgain, `key in keychain after restart: ${has2}; welcome shown again: ${welcomeAgain}`);

  // One chat to the free stand-in (it needs no project for a text answer: the classifier then the agent).
  if (!welcomeAgain) {
    const n0 = await (await fetch(`${S}/__log`)).json().then((l) => l.length).catch(() => 0);
    await d.type("[data-testid='chat-form'] textarea", "Fade in the first second of track 0.");
    await sleep(300);
    await d.keys(K.enter);
    let log = [];
    for (let i = 0; i < 40; i++) {
      await sleep(1500);
      log = await (await fetch(`${S}/__log`)).json().catch(() => []);
      const busy = await d.exec(() => document.querySelector("[data-testid='chat-form'] textarea")?.disabled);
      if (log.length > n0 && !busy && log.slice(n0).some((r) => r.tools > 0)) break;
    }
    await sleep(1500);
    const reply = await d.exec(() => [...document.querySelectorAll("[data-testid='message-bubble'][data-role='assistant']")].map((e) => e.innerText).join(" | "));
    await shot("chat");
    const mine = log.slice(n0);
    check("chat-reaches-standin", mine.some((r) => r.tools > 0) && reply.length > 0, `requests ${JSON.stringify(mine).slice(0, 600)}; reply "${reply.slice(0, 200)}"`);
  }
}

main().catch(async (e) => { note(`ERROR: ${String(e?.stack ?? e).slice(0, 800)}`); await shot("at-error"); }).finally(async () => {
  try { await d?.quit(); } catch {}
  save();
  process.exit(0);
});
