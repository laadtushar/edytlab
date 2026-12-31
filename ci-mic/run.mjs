// #866 checks against a simulated microphone (a loopback device: what the app
// plays comes back as its input). Drives the installed release build through
// tauri-driver, the way a person uses it. Throwaway: not part of the app or CI.
//
//   APP=<path to installed binary> HOST=windows|linux OUT=<dir> node run.mjs
//
// Steps (same as the Linux run of dev.951): Measure twice; start of a take;
// punch-in alignment; playback, an edit and undo, Export Selection; a 30 s
// take with Save As; crash recovery (Add, then Discard).
import { spawn, execFile, execFileSync } from "node:child_process";
import { promisify } from "node:util";
const execFileP = promisify(execFile);
import { mkdirSync, writeFileSync, readdirSync, statSync, existsSync, copyFileSync } from "node:fs";
import { join } from "node:path";
import { Driver, K } from "./webdriver.mjs";

const HOST = process.env.HOST ?? (process.platform === "win32" ? "windows" : "linux");
const APP = process.env.APP;
const OUT = process.env.OUT ?? join(process.cwd(), "mic-out");
const BASE = process.env.WORK ?? (HOST === "windows" ? "C:\\edytlab-test" : "/tmp/edytlab-test");
const FIX = process.env.FIXTURES ?? join(OUT, "fixtures");
const LONG_SEC = Number(process.env.LONG_SEC ?? 30);
const sep = HOST === "windows" ? "\\" : "/";
const P = (...a) => a.join(sep);
mkdirSync(OUT, { recursive: true });
mkdirSync(BASE, { recursive: true });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const results = { host: HOST, app: APP, build: process.env.BUILD_TAG, started: new Date().toISOString(), notes: [], checks: {} };
let shotN = 0;
const save = () => writeFileSync(join(OUT, "results.json"), JSON.stringify(results, null, 1));
const note = (t) => { console.log(t); results.notes.push(t); save(); };
const check = (name, pass, detail) => { results.checks[name] = { pass: !!pass, detail }; note(`${pass ? "PASS" : "FAIL"} ${name}: ${detail}`); };
const shotName = (label) => join(OUT, `${String(++shotN).padStart(2, "0")}-${label.replace(/[^a-z0-9]+/gi, "-").toLowerCase()}.png`);

// ---- host-specific pieces -------------------------------------------------
const host = HOST === "windows" ? {
  // Asynchronous: a synchronous call would block the event loop, so the WebDriver click that opens the dialog would never be sent.
  async dialog(mode, arg, shot) {
    try {
      const { stdout } = await execFileP("powershell", ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", join(import.meta.dirname, "win", "dialog.ps1"), mode, arg, shot ?? ""]);
      return stdout;
    } catch (e) { throw new Error(`dialog.ps1 ${mode} ${arg}: ${(e.stderr || e.stdout || e.message).toString().slice(-800)}`); }
  },
  play(file) {
    const p = spawn("powershell", ["-NoProfile", "-Command", `(New-Object Media.SoundPlayer '${file}').PlaySync()`], { stdio: "ignore" });
    return { stop: () => { try { execFileSync("taskkill", ["/F", "/T", "/PID", String(p.pid)], { stdio: "ignore" }); } catch {} } };
  },
  killApp() { execFileSync("taskkill", ["/F", "/IM", "edytlab-desktop.exe"], { stdio: "inherit" }); },
  screen(file) {
    execFileSync("powershell", ["-NoProfile", "-Command",
      `Add-Type -AssemblyName System.Windows.Forms,System.Drawing; $b=[System.Windows.Forms.Screen]::PrimaryScreen.Bounds; $m=New-Object System.Drawing.Bitmap $b.Width,$b.Height; $g=[System.Drawing.Graphics]::FromImage($m); $g.CopyFromScreen($b.Location,[System.Drawing.Point]::Empty,$b.Size); $m.Save('${file}')`]);
  },
} : {
  // Linux: the PulseAudio rig of the dev.951 run (/tmp/mic), used to prove this script before a Windows run.
  dialog(mode, arg, shot) {
    // Only the Discard confirmation reaches here on Linux (choosers go through the harness).
    const env = { ...process.env, DISPLAY: ":99" };
    const x = (...a) => execFileSync("xdotool", a, { env }).toString().trim();
    execFileSync("sleep", ["1.5"]);
    if (shot) execFileSync("import", ["-window", "root", shot], { env });
    // Return is Cancel (the safe default); OK sits where the dev.951 Linux run clicked it.
    x("mousemove", "877", "497"); x("click", "1");
    return "clicked OK on the confirmation";
  },
  play(file) {
    const env = { ...process.env, PULSE_SERVER: "unix:/tmp/mic/run/pulse/native" };
    const p = spawn("paplay", ["-d", "spk", file], { env, stdio: "ignore" });
    return { stop: () => { try { p.kill("SIGINT"); } catch {} } };
  },
  killApp() { execFileSync("pkill", ["-9", "-x", "edytlab-desktop"]); },
  screen(file) { execFileSync("import", ["-window", "root", file], { env: { ...process.env, DISPLAY: ":99" } }); },
};

// ---- driving --------------------------------------------------------------
let d;
async function boot() {
  d = await Driver.start({ application: APP });
  await d.waitFor("[data-testid='status-bar']", { timeout: 60000 });
}
const shot = async (label) => { const f = shotName(label); await d.screenshot(f); return f; };
const shotScreen = (label) => { const f = shotName(label); try { host.screen(f); } catch (e) { note(`screen shot failed: ${e.message}`); } return f; };
async function choose(selector, path, label) {
  if (HOST === "linux") {
    // The proven GTK answerer of the Linux harness (Ctrl+L, Alt+Home for folders).
    const { chooseThrough } = await import("/tmp/mic/harness/native.mjs");
    const f = label ? shotName(label) : null;
    await chooseThrough(d, selector, { path }, { shotDialog: f ? () => host.screen(f) : undefined });
    return;
  }
  // A click that opens a modal chooser may not return until the chooser closes: don't await it yet.
  const clicked = d.click(selector).catch((e) => e);
  note((await host.dialog("file", path, label ? shotName(label) : undefined)).trim());
  const r = await clicked;
  if (r instanceof Error) note(`click on ${selector} answered after the chooser: ${r.message.slice(0, 120)}`);
}
const texts = () => d.exec(() => document.body.innerText);
const clickText = (text) => d.exec((t) => {
  const b = [...document.querySelectorAll("button")].find((x) => x.textContent.trim().toLowerCase() === t.toLowerCase() && !x.disabled);
  if (!b) return false; b.click(); return true;
}, text);
// A project with nothing loaded has no session yet, and list_tracks says so.
const tracks = () => d.invoke("list_tracks").catch((e) => { if (/no session loaded/i.test(String(e))) return []; throw e; });
const wavInfo = (f) => JSON.parse(execFileSync(process.env.PYTHON ?? (HOST === "windows" ? "python" : "python3"), [join(import.meta.dirname, "analyze.py"), ...f]).toString());

async function measure(label) {
  await d.click("[data-testid='recording-latency-measure']");
  await d.until(async () => (await d.count("[data-testid='recording-latency-cancel']")) > 0, { timeout: 10000, label: "measure to start" });
  const r = await d.until(async () => {
    if (await d.count("[data-testid='recording-latency-refusal']")) return "REFUSED: " + (await d.text("[data-testid='recording-latency-refusal']"));
    if (await d.count("[data-testid='recording-latency-cancel']")) return false;
    const v = await d.text("[data-testid='recording-latency-value']");
    return /\d/.test(v) ? v : false;
  }, { timeout: 120000, label: "measure to finish" });
  await shot(label);
  return r;
}

async function main() {
  await boot();
  // First launch: keyless local provider, as in the Linux run.
  const first = await d.waitFor("[data-testid='settings']", { timeout: 20000 }).then(() => true, () => false);
  note(`first-launch welcome shown: ${first}`);
  if (first) {
    await sleep(600);
    await d.click("[data-testid='settings-provider-ollama']");
    await d.until(async () => (await d.count("[data-testid='settings']")) === 0, { label: "welcome to close" });
  }
  if ((await d.invoke("get_keychain_persistence"))?.persistent === false && await d.count("[data-testid='keychain-session-only']")) {
    await d.click("[data-testid='keychain-session-only'] button[aria-label='Dismiss warning']");
  }
  const proj = P(BASE, `demo-song-${Date.now() % 10000}`);
  mkdirSync(proj, { recursive: true });
  await choose("[data-testid='new-project-button']", proj, "new project folder chooser");
  await d.until(async () => (await d.invoke("list_recent_projects")).some((p) => (p.path ?? p) === proj), { timeout: 20000, label: "project" });
  note(`project ${proj}`);

  // 0. v0.12.0 candidate checks (RELEASE=1): Tauri 2.13's window, a file through the open dialog,
  //    the lane and the spectrogram lane drawn from the media server (#1370), the mix player
  //    playing through it, and (Windows) an MCP command pasted with quote marks (#1320).
  if (process.env.RELEASE === "1") try {
    note("app version: " + JSON.stringify(await d.invoke("plugin:app|version").catch((e) => `n/a (${String(e).slice(0, 80)})`)));
    note("user agent: " + (await d.exec(() => navigator.userAgent)));
    const n0 = (await tracks()).length;
    await choose("[data-testid='open-audio-button']", P(FIX, "sine40.wav"), "open audio chooser (release check)");
    await d.until(async () => (await tracks()).length > n0, { timeout: 30000, label: "the opened file's track" });
    const inked = (sel) => d.exec((s) => {
      const host = document.querySelector(s);
      const canvases = host ? [...host.querySelectorAll("canvas")] : [];
      const walk = (root) => root.querySelectorAll("*").forEach((e) => { if (e.shadowRoot) { e.shadowRoot.querySelectorAll("canvas").forEach((c) => canvases.push(c)); walk(e.shadowRoot); } });
      if (host) walk(host);
      return canvases.some((c) => {
        if (!c.width || !c.height) return false;
        try { const px = c.getContext("2d").getImageData(0, 0, c.width, c.height).data; for (let i = 3; i < px.length; i += 4 * 61) if (px[i] > 0) return true; } catch { return false; }
        return false;
      });
    }, sel);
    const laneErr = () => d.exec(() => document.querySelector("[data-testid='timeline-lane-error']")?.textContent ?? null);
    const wave = await d.until(() => inked("[data-testid='timeline-lane']"), { timeout: 45000, label: "waveform ink" }).then(() => true, () => false);
    check("rc-open-waveform", wave && (await laneErr()) === null, `sine40.wav opened through the native dialog; waveform drawn: ${wave}; lane error: ${await laneErr()}`);
    await shot("Release check: file opened, waveform drawn");

    await d.click("[data-testid='spectrogram-btn']");
    const spec = await d.until(() => inked("[data-testid='timeline-lane-spectrogram']"), { timeout: 45000, label: "spectrogram ink" }).then(() => true, () => false);
    const err2 = await laneErr();
    await shot("Release check: spectrogram lane");
    const track = (await tracks()).at(-1);
    const base = await d.invoke("media_server_url");
    const url = (p) => `${base}/file?p=${encodeURIComponent(p)}`;
    const status = (u) => d.exec((v) => fetch(v).then((r) => `status ${r.status} cors ${r.headers.get("access-control-allow-origin")}`, (e) => `failed ${e.name}`), u);
    const own = await status(url(track.audio_path));
    const outsidePath = HOST === "windows" ? "C:\\Windows\\win.ini" : "/etc/hostname";
    const outside = await status(url(outsidePath));
    const assetGone = [];
    for (const g of ["asset://localhost/" + encodeURIComponent(outsidePath), "http://asset.localhost/" + encodeURIComponent(outsidePath)]) assetGone.push(`${g.split("/")[0]}${g.startsWith("http") ? "//asset.localhost" : "//localhost"} -> ${await status(g)}`);
    const origin = await d.exec(() => location.origin);
    check("rc-spectrogram-media-server", spec && err2 === null && /^status 200/.test(own) && /^(status 404|failed)/.test(outside) && assetGone.every((x) => /failed/.test(x)),
      `spectrogram drawn: ${spec}; lane error: ${err2}; page origin ${origin}; media server ${base}; track file: ${own}; ${outsidePath}: ${outside}; asset protocol: ${assetGone.join("; ")}`);
    await d.click("[data-testid='spectrogram-btn']");

    // Render the mix (Preview), wait for the transport to hold it, then play: the mix player
    // streams the rendered file from the media server, and the playhead must move.
    await d.click("[data-testid='render-preview-button']");
    const rendered = await d.until(async () => /ready/i.test(await d.text("[data-testid='status-bar-state']")) && (await d.count("[data-testid='status-bar-mix-stale']")) === 0
      && (await d.attr("[data-testid='play-pause-button']", "data-mix-loaded")) === "true", { timeout: 60000, label: "the mix to render and load" }).then(() => true, (e) => String(e).slice(0, 160));
    const at = () => d.exec(() => Number(document.querySelector("[data-testid='timeline-playhead']")?.getAttribute("data-playhead-sec") ?? NaN));
    const p0 = await at();
    await d.click("[data-testid='play-pause-button']");
    const moved = await d.until(async () => ((await at()) - p0) > 1.5 && (await d.attr("[data-testid='play-pause-button']", "aria-label")) === "Pause", { timeout: 30000, label: "the playhead to move while playing" }).then(() => true, () => false);
    const p1 = await at();
    const label = await d.attr("[data-testid='play-pause-button']", "aria-label");
    await shot("Release check: playing");
    if (label === "Pause") await d.click("[data-testid='play-pause-button']");
    await sleep(800);
    const p2 = await at(); await sleep(1500); const p3 = await at();
    const mixErr = await laneErr();
    check("rc-mix-playback", rendered === true && moved && Math.abs(p3 - p2) < 0.05, `Preview rendered and loaded: ${rendered}; playhead ${p0} -> ${p1} while the button said "${label}"; after Pause it held at ${p2} (then ${p3}); lane error: ${mixErr}`);

    if (HOST === "windows" && process.env.MCP_COMMAND) {
      await d.click("[data-testid='open-settings-button']");
      await d.click("[data-testid='settings-tab-mcp']");
      await d.click("[data-testid='mcp-new']");
      await d.type("[data-testid='mcp-id']", "quoted");
      await d.type("[data-testid='mcp-command']", process.env.MCP_COMMAND);
      await d.type("[data-testid='mcp-args']", process.env.MCP_SCRIPT + "\nstdio");
      note(`MCP command typed: ${await d.exec(() => document.querySelector("[data-testid='mcp-command']").value)}`);
      await shot("Release check: MCP server with a quoted command");
      await d.click("[data-testid='mcp-save']");
      await d.until(async () => (await d.count("[data-testid='mcp-restart-quoted']")) > 0, { timeout: 15000, label: "the saved server's row" });
      await d.click("[data-testid='mcp-restart-quoted']");
      const row = await d.until(async () => {
        const t = await d.exec(() => document.querySelector("[data-testid='mcp-row-quoted']")?.innerText ?? "");
        return /\d+ tools/.test(t) ? t : (/error/i.test(t) ? "ERROR " + t : false);
      }, { timeout: 60000, label: "the MCP server to start" }).catch((e) => `never started: ${String(e).slice(0, 160)}`);
      const listed = await d.invoke("list_mcp_servers").catch((e) => String(e));
      await shot("Release check: MCP server started");
      check("rc-mcp-quoted-command", /\d+ tools/.test(row) && !/^ERROR/.test(row), `row: ${row.replace(/\s+/g, " ")}; list_mcp_servers: ${JSON.stringify(listed).slice(0, 400)}`);
      await d.exec(() => { const b = [...document.querySelectorAll("[data-testid='settings'] button")].find((x) => /close/i.test(x.getAttribute("aria-label") || "")); b && b.click(); });
      await d.until(async () => (await d.count("[data-testid='settings']")) === 0, { label: "settings to close" });
    }

    // v0.13.0: the chat against the free stand-in (ci-mic/standin-anthropic.mjs), no paid calls.
    if (process.env.STANDIN_URL) {
      const S = process.env.STANDIN_URL;
      // On a first launch the welcome (Settings in onboarding mode) is already open; opening Settings
      // again mounts a second copy under it, and the fields then match the hidden one first.
      const welcome = (await d.count("[data-testid='settings']")) > 0;
      note(`settings already open (first-launch welcome): ${welcome}`);
      if (!welcome) {
        await d.click("[data-testid='open-settings-button']");
        await d.waitFor("[data-testid='settings']");
      }
      await sleep(600);
      await d.click("[data-testid='settings-provider-anthropic']");
      await d.exec(() => { const el = document.querySelector("[data-testid='settings-base-url-input']"); el.focus(); el.select(); });
      await d.type("[data-testid='settings-base-url-input']", S);
      await sleep(800);
      await d.type("[data-testid='settings-key-input']", "sk-ant-standin-not-a-key");
      await sleep(300);
      // The first-launch dialog can re-render after the base URL changes and drop what was typed:
      // read both fields back and set any that did not take through React's own value setter.
      for (const [id, want] of [["settings-base-url-input", S], ["settings-key-input", "sk-ant-standin-not-a-key"]]) {
        const got = await d.exec((sel) => document.querySelector(sel)?.value ?? null, `[data-testid='${id}']`);
        if (got !== want) {
          await d.exec((sel, v) => { const el = document.querySelector(sel); const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set; set.call(el, v); el.dispatchEvent(new Event("input", { bubbles: true })); }, `[data-testid='${id}']`, want);
          note(`${id} read back ${JSON.stringify(got === null ? null : got.length)} chars after typing; set it directly`);
        }
      }
      note("model field before save: " + (await d.exec(() => document.querySelector("[data-testid='settings-model-input']")?.value ?? "(none)")));
      await d.click("[data-testid='settings-save-button']");
      await d.until(async () => {
        if (await d.count("[data-testid='settings-continue-button']")) { await d.click("[data-testid='settings-continue-button']"); return false; }
        if (await d.count("[data-testid='settings-save-error']")) throw new Error("save failed: " + (await d.text("[data-testid='settings-save-error']")));
        return (await d.count("[data-testid='settings']")) === 0 || (await d.exec(() => /saved/i.test(document.querySelector("[data-testid='settings']")?.innerText ?? "")));
      }, { timeout: 30000, label: "the Anthropic settings to save" });
      if (await d.count("[data-testid='settings']")) {
        await d.exec(() => { const b = [...document.querySelectorAll("[data-testid='settings'] button")].find((x) => /close/i.test(x.getAttribute("aria-label") || "")); b && b.click(); });
        await d.until(async () => (await d.count("[data-testid='settings']")) === 0, { label: "settings to close" });
      }
      const before = await d.invoke("get_session_head");
      await d.type("[data-testid='chat-form'] textarea", "Fade in the first second of track 0.");
      await sleep(300);
      await d.keys(K.enter);
      const done = await d.until(async () => {
        const plan = await d.exec(() => [...document.querySelectorAll("button")].find((b) => /^run( plan)?$/i.test(b.textContent.trim()) && !b.disabled));
        if (plan) await clickText("Run");
        const badges = await d.exec(() => [...document.querySelectorAll("[data-testid='tool-badge']")].map((e) => e.getAttribute("data-status") + " " + e.textContent.trim().slice(0, 60)));
        const busy = await d.exec(() => document.querySelector("[data-testid='chat-form'] textarea")?.disabled);
        return !busy && badges.length ? badges : false;
      }, { timeout: 120000, label: "the chat turn to end" }).catch((e) => `never ended: ${String(e).slice(0, 160)}`);
      const head = await d.invoke("get_session_head");
      const text = await d.exec(() => [...document.querySelectorAll("[data-testid='message-bubble'][data-role='assistant']")].map((e) => e.innerText).join(" | "));
      const log = await (await fetch(`${S}/__log`)).json().catch((e) => [String(e)]);
      const chat = Array.isArray(log) ? log.filter((r) => r.tools > 0) : [];
      await shot("Release check: chat on the stand-in");
      const ok = Array.isArray(done) && done.some((b) => /^ok .*fade/i.test(b)) && head !== before && !/now\.Done/.test(text)
        && chat.length >= 2 && chat.every((r) => r.model === "claude-sonnet-5-6" && !r.thinking?.display && !r.beta && r.lastBlockCached);
      check("rc-chat-standin", ok, `badges ${JSON.stringify(done)}; head moved ${head !== before}; reply "${text.slice(0, 200)}"; stand-in requests ${JSON.stringify(log).slice(0, 700)}`);
    }
  } catch (e) {
    note(`release checks stopped: ${String(e?.stack ?? e).slice(0, 600)}`);
    try { await shot("Release check stopped here"); } catch {}
    // Leave no dialog open over the window, or the microphone checks that follow click into it.
    try {
      await d.exec(() => { const b = [...document.querySelectorAll("[data-testid='settings'] button")].find((x) => /close/i.test(x.getAttribute("aria-label") || "")); b && b.click(); });
      if (await d.count("[data-testid='settings']")) await d.keys(K.escape ?? "\uE00C");
    } catch {}
    check("rc-section", false, String(e).slice(0, 300));
  }
  if (process.env.RELEASE === "1") {
    const proj2 = P(BASE, `demo-song-${Date.now() % 10000}-mic`);
    mkdirSync(proj2, { recursive: true });
    await choose("[data-testid='new-project-button']", proj2, "fresh project for the microphone checks");
    await d.until(async () => (await d.invoke("list_recent_projects")).some((p) => (p.path ?? p) === proj2), { timeout: 20000, label: "fresh project" });
    note(`microphone checks continue in a fresh project ${proj2}`);
  }

  // 1. Measure, twice.
  await d.click("[data-testid='open-settings-button']");
  await d.click("[data-testid='settings-tab-audio']");
  await d.waitFor("[data-testid='recording-latency']");
  note("devices: " + (await d.text("[data-testid='recording-latency']")).replace(/\s+/g, " ").slice(0, 300));
  const m1 = await measure("Measure 1");
  const m2 = await measure("Measure 2");
  const ms = [m1, m2].map((v) => (/^REFUSED/.test(v) ? NaN : Number(/([\d.]+)\s*ms/.exec(v)?.[1])));
  check("measure", ms.every((v) => v > 0) && Math.abs(ms[0] - ms[1]) <= 2, `Measure 1 "${m1}", Measure 2 "${m2}"`);
  note("get_recording_latency: " + JSON.stringify(await d.invoke("get_recording_latency")));
  await d.exec(() => { const b = [...document.querySelectorAll("[data-testid='settings'] button")].find((x) => /close/i.test(x.getAttribute("aria-label") || "")); b && b.click(); });
  await d.until(async () => (await d.count("[data-testid='settings']")) === 0, { label: "settings to close" });

  // 2. Start of a take: a take's length must match the time between the Record and Stop clicks,
  //    and a tone started 1 s after Record must sit about 1 s into the take.
  {
    const n0 = (await tracks()).length;
    const c0 = Date.now();
    await d.click("[data-testid='record-btn']");
    await sleep(1000);
    const p0 = Date.now();
    const pl = host.play(P(FIX, "sine40.wav"));
    await sleep(4000);
    const s0 = Date.now();
    await d.click("[data-testid='record-btn']");
    pl.stop();
    await d.until(async () => (await tracks()).length > n0, { timeout: 30000, label: "take" });
    const t = (await tracks()).at(-1);
    const info = wavInfo(["take", t.audio_path]);
    const wall = (s0 - c0) / 1000;
    note(`start of take: Record at 0, tone at ${(p0 - c0) / 1000}s, Stop at ${wall}s; take ${info.seconds}s, tone found at ${info.onset}s`);
    check("take-start", info.seconds >= wall - 0.3 && info.onset != null && info.onset >= 0.7, `take ${info.seconds.toFixed(3)} s for ${wall.toFixed(3)} s between clicks; tone (started ${((p0 - c0) / 1000).toFixed(2)} s after Record, plus player start-up) at ${info.onset} s in the take`);
    await shot("After the start-of-take check");
  }
  // 2b. Head of a take while sound is ALREADY playing: settles whether the first ~0.4 s of a take
  //     (seen on a real laptop as near-silence) is added by the app/WASAPI path or comes from the
  //     microphone hardware. On this clean loop the tone must be there from the first sample.
  {
    const n0 = (await tracks()).length;
    const pl = host.play(P(FIX, "sine40.wav"));
    await sleep(2500);
    const c0 = Date.now();
    await d.click("[data-testid='record-btn']");
    await sleep(3000);
    const s0 = Date.now();
    await d.click("[data-testid='record-btn']");
    pl.stop();
    await d.until(async () => (await tracks()).length > n0, { timeout: 30000, label: "warm take" });
    const info = wavInfo(["take", (await tracks()).at(-1).audio_path]);
    const wall = (s0 - c0) / 1000;
    check("take-head", info.onset != null && info.onset <= 0.05 && info.seconds >= wall - 0.3, `tone playing before Record: take ${info.seconds.toFixed(3)} s for ${wall.toFixed(3)} s between clicks; tone present from ${info.onset} s (peak ${info.peak?.toFixed(3)}, dropouts ${info.glitches})`);
  }

  // 3. Punch into track 2 (silence) while track 1 (beat) plays, then check alignment.
  const before0 = (await tracks()).length;
  await choose("[data-testid='open-audio-button']", P(FIX, "beat.wav"), "open audio chooser");
  await d.until(async () => (await d.count("[data-testid='timeline-lane']")) >= before0 + 1, { timeout: 30000, label: "beat lane" });
  await sleep(1000);
  await choose("[data-testid='open-audio-button']", P(FIX, "silence.wav"));
  await d.until(async () => (await d.count("[data-testid='timeline-lane']")) >= before0 + 2, { timeout: 30000, label: "lanes" });
  await sleep(1500);
  const all = await tracks();
  const beatIdx = all.findIndex((t) => /beat/i.test(t.name)), silIdx = all.findIndex((t) => /silence/i.test(t.name));
  note(`tracks: ${all.map((t) => t.name).join(", ")}`);
  const surf = `[data-testid='timeline-lane-surface']`;
  const r = await d.rect(surf);
  await d.drag(surf, -r.width / 8, 0, r.width / 8, 0);
  await d.waitFor("[data-testid='status-bar-selection']");
  note("selection: " + (await d.text("[data-testid='status-bar-selection']")));
  const punchOnce = async (tag) => {
    const before = JSON.stringify(await tracks());
    await d.click("[data-testid='punch-btn']");
    await d.waitFor("[data-testid='punch-panel']");
    await d.exec((name) => {
      const s = document.querySelector("[data-testid='punch-track']");
      const o = [...s.options].find((x) => x.textContent.toLowerCase().includes(name)) ?? s.options[s.options.length - 1];
      Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, "value").set.call(s, o.value);
      s.dispatchEvent(new Event("change", { bubbles: true }));
    }, "silence");
    await shot("Punch panel");
    await d.click("[data-testid='punch-start']");
    await d.until(async () => (await d.count("[data-testid='punch-panel']")) === 0 && JSON.stringify(await tracks()) !== before, { timeout: 90000, label: "punch take" });
    await sleep(1500);
    await shot("After the punch");
    const solo = async (i, name) => {
      await d.invoke("set_track_soloed", { track: i, soloed: true });
      const h = await d.invoke("get_session_head");
      const out = P(BASE, `render-${name}.wav`);
      await d.invoke("render_range", { nodeId: h?.id ?? h?.node ?? h, startSec: 0, endSec: 20, outPath: out });
      await d.invoke("set_track_soloed", { track: i, soloed: false });
      return out;
    };
    const rb = await solo(beatIdx, "beat"), rt = await solo(silIdx, "take");
    // Keep both renders as evidence, to re-check the alignment off the runner.
    for (const [f, n] of [[rb, "beat"], [rt, "take"]]) { try { copyFileSync(f, join(OUT, `punch-${tag}-${n}.wav`)); } catch {} }
    return { al: wavInfo(["align", rb, rt]), rb, rt };
  };
  const lat = await d.invoke("get_recording_latency");
  let al;
  if (lat?.latency) {
    ({ al } = await punchOnce("measured"));
    check("punch-alignment", Math.abs(al.lag_ms) <= 2 && al.corr >= 0.9, `take span ${al.span}, lag ${al.lag_ms.toFixed(2)} ms, correlation ${al.corr.toFixed(4)}`);
  } else {
    // Measure refused, so no latency is stored and Punch cannot run. Type one in (the app's own
    // manual entry), punch, correct it by the lag found, and punch again: the second punch must
    // land within 2 ms. This proves the punch path is consistent once its latency is right,
    // NOT that Measure works.
    const guess = 20;
    await d.invoke("set_recording_latency", { latencyMs: guess });
    const r1 = (await punchOnce("manual-1")).al;
    const fixed = guess + r1.lag_ms;
    await d.invoke("set_recording_latency", { latencyMs: fixed });
    al = (await punchOnce("manual-2")).al;
    check("punch-alignment", Math.abs(al.lag_ms) <= 2 && al.corr >= 0.9, `MANUAL latency (Measure refused): first punch at ${guess} ms lagged ${r1.lag_ms.toFixed(2)} ms; second punch at ${fixed.toFixed(2)} ms: take span ${al.span}, lag ${al.lag_ms.toFixed(2)} ms, correlation ${al.corr.toFixed(4)}`);
  }

  // 4. Playback, an edit and its undo, Export Selection.
  await d.click("[data-testid='play-pause-button']");
  await sleep(2500);
  note("while playing: " + (await d.exec(() => document.body.innerText.match(/(READY|PLAYING|IDLE|PAUSED)[^\n]*/)?.[0] ?? "?")));
  await shot("Playback running");
  await d.click("[data-testid='play-pause-button']");
  const n0 = (await tracks()).length;
  await d.click("[data-testid='track-menu-btn-0']");
  await d.click("[data-testid='track-duplicate-0']");
  await d.until(async () => (await tracks()).length === n0 + 1, { label: "duplicate" });
  await sleep(1000);
  await shot("After duplicating track 1");
  await d.exec(() => document.activeElement?.blur?.());
  await d.keys(K.ctrl ?? "\uE009", "z");
  await d.until(async () => (await tracks()).length === n0, { label: "undo duplicate" });
  check("edit-undo", true, `duplicate ${n0} -> ${n0 + 1} tracks, Ctrl+Z back to ${n0}`);
  const rr = await d.rect(surf);
  await d.drag(surf, -rr.width / 2 + 2, 0, rr.width / 2 - 2, 0);
  await d.waitFor("[data-testid='status-bar-selection']");
  const stem = `export-${Date.now() % 10000}`;
  await choose("[data-testid='export-selection-btn']", P(BASE, `${stem}.wav`), "export save chooser");
  let out;
  try {
    await d.until(async () => { out = readdirSync(BASE).filter((f) => f.startsWith(stem)).map((f) => P(BASE, f))[0]; try { return out && statSync(out).size > 100000; } catch { return false; } }, { timeout: 60000, label: "export file" });
  } catch (e) {
    // Say where an export did land, if anywhere, before failing.
    for (const dir of [BASE, FIX]) { try { note(`files in ${dir}: ` + readdirSync(dir).map((f) => `${f} ${statSync(P(dir, f)).size}`).join(", ")); } catch {} }
    note("page text: " + (await d.exec(() => document.body.innerText.slice(0, 600))).replace(/\s+/g, " "));
    throw e;
  }
  await sleep(1000);
  check("export", statSync(out).size > 100000, `${out.split(sep).pop()} ${statSync(out).size} bytes`);
  await shot("After Export Selection");

  // 5. A long take of a 997 Hz tone: no gaps, the right length, no "lost" warning; Save As keeps it.
  {
    const t0 = (await tracks()).length;
    const c0 = Date.now();
    await d.click("[data-testid='record-btn']");
    await d.until(async () => /Stop/.test(await d.text("[data-testid='record-btn']")), { label: "Record to turn into Stop" });
    await sleep(2000);
    const play = host.play(P(FIX, "sine190.wav"));
    await sleep(LONG_SEC * 1000);
    await d.click("[data-testid='record-btn']");
    const wall = (Date.now() - c0) / 1000;
    play.stop();
    await d.until(async () => (await tracks()).length > t0, { timeout: 60000, label: "the take to load" });
    await sleep(1500);
    const rec = (await tracks()).at(-1);
    try { copyFileSync(rec.audio_path, join(OUT, "long-take.wav")); } catch {}
    const info = wavInfo(["take", rec.audio_path]);
    const lost = /lost/i.test(await texts());
    check("long-take", info.glitches === 0 && info.tone_seconds >= LONG_SEC - 1 && info.seconds >= wall - 0.5 && !lost,
      `take ${info.seconds.toFixed(3)} s for ${wall.toFixed(3)} s between clicks, ${info.tone_seconds.toFixed(3)} s of tone, ${info.glitches} glitches${info.glitches ? " at " + JSON.stringify(info.first_glitches) + " s" : ""}, "lost" on screen: ${lost}`);
    await shot("After the long take");
    const copy = P(BASE, `copy-${Date.now() % 10000}`);
    note("save_project_as: " + JSON.stringify(await d.invoke("save_project_as", { dest: copy })).slice(0, 200));
    await choose("[data-testid='open-project-button']", copy, "open copy chooser");
    await sleep(3000);
    const recCopy = (await tracks()).find((t) => t.name === rec.name);
    check("save-as", !!recCopy, `copy opened, "${rec.name}" there: ${!!recCopy}`);
    await choose("[data-testid='open-project-button']", proj);
    await sleep(3000);
  }

  // 6. Crash recovery: kill the app 30 s into a take; on reopening, Add it, then (second time) Discard it.
  for (const action of ["add", "discard"]) {
    await d.click("[data-testid='record-btn']");
    await sleep(800);
    const p2 = host.play(P(FIX, "sine40.wav"));
    await sleep(30000);
    host.killApp();
    p2.stop();
    note(`${action}: killed the app mid-take`);
    await sleep(10000);
    try { await Promise.race([d.quit(), sleep(5000)]); } catch {}
    await boot();
    await sleep(2000);
    // Reopen it from the start screen's Recent list, as a person would after a crash. (The folder
    // chooser right after a restart answered "You can't open this location using this program"
    // in run 18: a harness timing problem with the address bar, not the app.)
    const fromRecent = await d.exec((dir) => {
      const b = [...document.querySelectorAll("button, a, [role='button'], li")].find((x) => x.textContent.includes(dir));
      if (!b) return false; b.click(); return true;
    }, proj);
    note(`${action}: reopened from Recent: ${fromRecent}`);
    if (!fromRecent) await choose("[data-testid='open-project-button']", proj);
    try {
      await d.until(async () => /add to project/i.test(await texts()), { timeout: 30000, label: "interrupted-take notice" });
    } catch (e) {
      // Say what the backend offers and which files changed in the last 3 minutes, before failing.
      try { note(`no notice: interrupted_takes ${JSON.stringify(await d.invoke("interrupted_takes")).slice(0, 300)}`); } catch (x) { note("interrupted_takes failed: " + x.message); }
      const recent = [];
      const walk = (dir, depth) => { if (depth > 5) return; for (const f of readdirSync(dir)) { const q = P(dir, f); try { const st = statSync(q); if (st.isDirectory()) walk(q, depth + 1); else if (Date.now() - st.mtimeMs < 180000) recent.push(`${q.slice(BASE.length)} ${st.size}`); } catch {} } };
      try { walk(BASE, 0); } catch {}
      note("files changed in the last 3 min: " + recent.join(", "));
      note("open project: " + proj + "; page: " + (await texts()).replace(/\s+/g, " ").slice(0, 300));
      throw e;
    }
    await shot(`Interrupted take notice (${action})`);
    const pending = await d.invoke("interrupted_takes");
    note(`${action}: interrupted_takes ${JSON.stringify(pending).slice(0, 300)}`);
    if (action === "add") {
      const k0 = (await tracks()).length;
      await clickText("Add to project");
      await d.until(async () => (await tracks()).length > k0, { timeout: 30000, label: "recovered take loaded" });
      const r2 = (await tracks()).at(-1);
      const info = wavInfo(["take", r2.audio_path]);
      try { copyFileSync(r2.audio_path, join(OUT, "crash-recovered.wav")); } catch {}
      check("crash-add", info.seconds >= 25 && info.glitches === 0, `recovered "${r2.name}": ${info.seconds.toFixed(3)} s, ${info.tone_seconds.toFixed(3)} s of tone, ${info.glitches} glitches${info.glitches ? " at " + JSON.stringify(info.first_glitches) + " s" : ""}`);
      await shot("After Add to project");
    } else {
      const clicked = clickText("Discard");
      await sleep(500);
      note((await host.dialog("button", "OK", shotName("Discard confirmation"))).trim());
      await clicked;
      await sleep(3000);
      const left = await d.invoke("interrupted_takes");
      const shown = /add to project/i.test(await texts());
      check("crash-discard", Array.isArray(left) && left.length === 0 && !shown, `after OK: interrupted_takes ${JSON.stringify(left)}, notice shown: ${shown}`);
      await shot("After Discard");
    }
  }
}

try {
  await main();
} catch (e) {
  note(`ERROR: ${e.stack ?? e}`);
  results.error = String(e.message ?? e);
  try { await shot("At the error"); } catch {}
  shotScreen("Screen at the error");
} finally {
  results.finished = new Date().toISOString();
  const names = ["measure", "take-start", "take-head", "punch-alignment", "edit-undo", "export", "long-take", "save-as", "crash-add", "crash-discard"];
  if (process.env.RELEASE === "1") names.push(...Object.keys(results.checks).filter((n) => n.startsWith("rc-")));
  results.passed = !results.error && names.every((n) => results.checks[n]?.pass);
  save();
  try { await d?.quit(); } catch {}
  console.log(`RESULT ${results.passed ? "PASS" : "FAIL"}`);
  process.exit(results.passed ? 0 : 1);
}
