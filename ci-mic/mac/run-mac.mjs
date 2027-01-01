// Simulated-microphone check of the shipped macOS app (#866), driven through the accessibility
// tree because WKWebView has no WebDriver. BlackHole 2ch is both the default output and input,
// so what the app (or afplay) plays comes back as its microphone. Same checks as run.mjs on
// Windows; takes are read from the project's audio store on disk, and a punch's placement from
// its node files (analyze.py punchcheck), since nothing here can call the app's commands.
// Throwaway: lives only on the test branch.
// v0.12.0 candidate run: section 0 adds the release checks (window, open panel, spectrogram from the media server, mix player).
import { execFileSync, spawn } from "node:child_process";
import { copyFileSync, mkdirSync, writeFileSync, readdirSync, statSync, existsSync, realpathSync } from "node:fs";
import { join } from "node:path";

const APP = process.env.APP;
const OUT = process.env.OUT ?? join(process.cwd(), "sim-out");
const FIX = join(OUT, "fixtures");
mkdirSync(process.env.WORK ?? "/tmp/edytlab-test", { recursive: true });
// /tmp is a link to /private/tmp, and the app shows (and matches) the real path.
const BASE = realpathSync(process.env.WORK ?? "/tmp/edytlab-test");
const LONG_SEC = 30;
const HERE = import.meta.dirname;
mkdirSync(FIX, { recursive: true });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const results = { host: "macos", app: APP, build: process.env.BUILD_TAG, started: new Date().toISOString(), notes: [], checks: {} };
const save = () => writeFileSync(join(OUT, "results.json"), JSON.stringify(results, null, 1));
const note = (t) => { console.log(t); results.notes.push(t); save(); };
const check = (name, pass, detail) => { results.checks[name] = { pass: !!pass, detail }; note(`${pass ? "PASS" : "FAIL"} ${name}: ${detail}`); };
let shotN = 0;
const shot = (label) => { const f = join(OUT, `mac-${String(++shotN).padStart(2, "0")}-${label.replace(/[^a-z0-9]+/gi, "-").toLowerCase()}.png`); try { execFileSync("screencapture", ["-x", f]); } catch {} return f; };

const ax = (...args) => execFileSync("osascript", ["-l", "JavaScript", join(HERE, "ax.js"), ...args], { timeout: 60000 }).toString().trim();
const click = (re, role) => note("  " + ax("click", re, ...(role ? [role] : [])));
const has = (re, role) => ax("has", re, ...(role ? [role] : [])) === "yes";
const texts = () => ax("texts");
const esc = (s) => s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
async function until(fn, { timeout = 30000, every = 500, label = "condition" } = {}) {
  const end = Date.now() + timeout; let last;
  while (Date.now() < end) { try { last = await fn(); if (last) return last; } catch (e) { last = e.message; } await sleep(every); }
  throw new Error(`timed out waiting for ${label} (last: ${String(last).slice(0, 200)})`);
}
const analyze = (...a) => JSON.parse(execFileSync("python3", [join(HERE, "..", "analyze.py"), ...a]).toString());
function play(file) {
  const p = spawn("afplay", [file], { stdio: "ignore" });
  return { stop: () => { try { p.kill("SIGKILL"); } catch {} } };
}
// Takes land in the project's audio store as <blake3>.wav; the newest one not seen before is the take.
const store = (proj) => join(proj, ".audiograph", "clipboard");
const wavs = (proj) => { try { return readdirSync(store(proj)).filter((f) => f.endsWith(".wav")); } catch { return []; } };
async function newTake(proj, before, label) {
  return until(() => {
    const fresh = wavs(proj).filter((f) => !before.includes(f)).map((f) => ({ f, t: statSync(join(store(proj), f)).mtimeMs })).sort((a, b) => b.t - a.t);
    return fresh.length ? fresh[0].f : false;
  }, { timeout: 30000, label });
}
const launch = async () => {
  execFileSync("open", [APP]);
  await until(() => has("Record", "AXButton"), { timeout: 60000, label: "the app window" });
  await sleep(1500);
};
const RECORD = "^\\s*(⏺\\s*)?Record\\s*$", STOP = "Stop\\s*$";
// #1422 / PR 1471: the warning the app shows when the system dropped audio from a take (or "none").
results.warnings = {};
const warning = (label) => { const l = texts().split("\n").find((x) => /never reached edytlab|reported a dropout|\d+ dropouts/i.test(x)); results.warnings[label] = l ? l.trim() : "none"; note(`${label}: dropped-audio warning: ${results.warnings[label]}`); };

let micPromptNoted = false;
async function measure(label) {
  click("^Measure( again)?$", "AXButton");
  await sleep(2500);
  for (let i = 0; i < 3; i++) {
    const allow = ax("allow-mic");
    if (/^no /.test(allow)) { if (!micPromptNoted) note("microphone prompt: none"); break; }
    const m = allow.match(/^at (\d+),(\d+)/);
    if (m) execFileSync("cliclick", [`c:${m[1]},${m[2]}`]); else break;
    note(`microphone prompt: macOS asked; clicked Allow (${allow})`);
    await sleep(2000);
  }
  micPromptNoted = true;
  if (!has("^Cancel$", "AXButton")) click("^Measure( again)?$", "AXButton");
  // A refusal can come back before the accessibility tree ever shows Cancel (a dropout ends the test at once): read the result either way.
  const started = await until(() => has("^Cancel$", "AXButton"), { timeout: 10000, label: "measure to start" }).then(() => true, () => false);
  if (!started) note(`${label}: Cancel never seen; reading the result line`);
  const r = await until(() => {
    if (has("^Cancel", "AXButton")) return false;
    const t = texts();
    const refused = t.split("\n").find((l) => /heard \d of|disagree|not steady|couldn'?t|no sound|refus/i.test(l));
    if (refused) return "REFUSED: " + refused;
    // The result line reads "10.7 ms (steady to 0.0 ms) · measured just now"; the intro above it also says "measured".
    const v = t.split("\n").find((l) => /^\s*[\d.]+\s*ms\b/.test(l)) ?? t.split("\n").find((l) => /measured just now/i.test(l));
    return v ?? "finished (no value line found)";
  }, { timeout: 120000, every: 1000, label: "measure to finish" });
  shot(label);
  return r;
}

async function main() {
  note("permissions granted in advance: the dmg bundle re-signed ad hoc on this machine (code unchanged) so macOS can match a grant, then microphone for app.edytlab.desktop (user TCC.db), Accessibility for osascript, bash, zsh and node (system TCC.db)");
  execFileSync("python3", [join(HERE, "..", "analyze.py"), "fixtures", FIX]);
  await launch();
  shot("Launch");
  if (has("^Ollama \\(local\\)$", "AXRadioButton")) {
    note("first-launch welcome shown: true");
    if (process.env.STANDIN_URL && !process.env.MAC_SWITCH) {
      // v0.13.0 chat check: Anthropic through the free stand-in (dummy key, no paid calls).
      click("^Anthropic$", "AXRadioButton");
      await sleep(800);
      note("  " + ax("type", "Anthropic API key", "sk-ant-standin-not-a-key"));
      note("  " + ax("type", "^Base URL$", process.env.STANDIN_URL));
    } else click("^Ollama \\(local\\)$", "AXRadioButton");
    await sleep(800);
    if (has("^Save & Continue$", "AXButton")) click("^Save & Continue$", "AXButton");
    await until(() => !has("^Save & Continue$", "AXButton"), { label: "welcome to close" });
  }
  if (process.env.MAC_SWITCH && process.env.STANDIN_URL) {
    // PR 1444: Ollama at the welcome, then Settings > Anthropic with a (made-up) key and the stand-in,
    // Save: Settings closes and the Welcome must not come back over the saved key.
    await sleep(1500);
    click("^Open settings$", "AXButton");
    await sleep(1200);
    click("^Anthropic$", "AXRadioButton");
    await sleep(1500);
    note("  " + ax("type", "Anthropic API key", "sk-ant-standin-not-a-key"));
    note("  " + ax("type", "^Base URL$", process.env.STANDIN_URL));
    await sleep(800);
    shot("Settings: Anthropic key typed after Ollama");
    click("^Save & Continue$", "AXButton");
    await sleep(4000);
    const t = texts();
    const welcome = /Welcome/.test(t), still = has("^Save & Continue$", "AXButton");
    shot("After Save: switched to Anthropic");
    check("rc-switch-save", !welcome && !still, `after Save: Welcome on screen ${welcome}; Save button still shown ${still}`);
    if (still) { try { click("^Close settings$", "AXButton"); } catch {} }
  }
  let proj = join(BASE, `demo-song-${Date.now() % 10000}`);
  mkdirSync(proj, { recursive: true });
  click("^NEW PROJECT", "AXButton");
  note("  " + ax("open", proj));
  await until(() => existsSync(join(proj, ".audiograph")), { timeout: 20000, label: "project folder" });
  note(`project ${proj}`);
  shot("New project");

  // 0. v0.12.0 candidate checks: Tauri 2.13's window, a file through the open panel, the lane and the
  //    spectrogram lane loaded from the media server (#1370: a failed load shows the lane's error
  //    text), and the mix player playing through it (its button turns to Pause).
  try {
    const errRe = /error|failed|could not|not supported|refused/i;
    const errs = () => texts().split("\n").filter((l) => errRe.test(l));
    const e0 = errs();
    click("^OPEN AUDIO", "AXButton");
    note("  " + ax("open", join(FIX, "sine40.wav")));
    await until(() => /sine40/i.test(texts()), { timeout: 30000, label: "the opened file's lane" });
    await sleep(3000);
    const e1 = errs().filter((l) => !e0.includes(l));
    shot("Release check file opened");
    check("rc-open-waveform", e1.length === 0, `sine40.wav opened through the open panel; new error text: ${JSON.stringify(e1)}`);
    click("Toggle spectrogram|^Spec$", "AXButton");
    await sleep(8000);
    const e2 = errs().filter((l) => !e0.includes(l));
    shot("Release check spectrogram lane");
    check("rc-spectrogram-media-server", e2.length === 0, `spectrogram on (decoded from the media server); new error text after 8 s: ${JSON.stringify(e2)}; see the screenshot`);
    click("Toggle spectrogram|^Spec$", "AXButton");
    await sleep(1000);
    click("^Play$", "AXButton");
    const playing = await until(() => has("^Pause$", "AXButton"), { timeout: 45000, label: "the mix player to play" }).then(() => true, () => false);
    await sleep(2500);
    const still = has("^Pause$", "AXButton");
    const e3 = errs().filter((l) => !e0.includes(l));
    shot("Release check playing");
    if (still) click("^Pause$", "AXButton");
    check("rc-mix-playback", playing && still && e3.length === 0, `Play turned to Pause: ${playing}, still playing 2.5 s later: ${still}; new error text: ${JSON.stringify(e3)}`);
    if (process.env.STANDIN_URL) {
      const S = process.env.STANDIN_URL;
      note("  " + ax("type", "^Message$", "Fade in the first second of track 0."));
      click("^Send message$", "AXButton");
      const log = await until(async () => {
        if (has("^Run$", "AXButton")) click("^Run$", "AXButton");
        const l = await (await fetch(`${S}/__log`)).json();
        const chat = l.filter((r) => r.tools > 0);
        return chat.length >= 2 && /fades in over its first second|now fades in/i.test(texts()) ? l : false;
      }, { timeout: 120000, label: "the chat turn to end" }).catch(async (e) => ({ error: String(e).slice(0, 160), log: await (await fetch(`${S}/__log`)).json().catch(() => null) }));
      const all = texts();
      shot("Release check chat on the stand-in");
      const chat = Array.isArray(log) ? log.filter((r) => r.tools > 0) : [];
      const ok = chat.length >= 2 && chat.every((r) => r.model === "claude-sonnet-5-6" && !r.thinking?.display && !r.beta && r.lastBlockCached) && !/now\.Done/.test(all);
      check("rc-chat-standin", ok, `stand-in requests ${JSON.stringify(log).slice(0, 700)}; text has the reply: ${/now fades in/i.test(all)}`);
    }
  } catch (e) {
    note(`release checks stopped: ${String(e?.stack ?? e).slice(0, 600)}`);
    shot("Release check stopped here");
    check("rc-section", false, String(e).slice(0, 300));
  }
  // The microphone checks continue in a fresh project, so nothing from these checks plays into a take.
  proj = join(BASE, `demo-song-${Date.now() % 10000}-mic`);
  mkdirSync(proj, { recursive: true });
  click("^NEW PROJECT", "AXButton");
  note("  " + ax("open", proj));
  await until(() => existsSync(join(proj, ".audiograph")), { timeout: 20000, label: "fresh project folder" });
  note(`microphone checks continue in a fresh project ${proj}`);

  // 1. Measure, twice; if it refuses, type a latency in (the app's own manual entry) for the punch.
  click("^Open settings$", "AXButton");
  await sleep(800);
  click("^Audio$");
  await sleep(800);
  const m1 = await measure("Measure 1");
  const m2 = await measure("Measure 2");
  const ms = [m1, m2].map((v) => (/^REFUSED/.test(v) ? NaN : Number(/([\d.]+)\s*ms/.exec(v)?.[1])));
  check("measure", ms.every((v) => v > 0) && Math.abs(ms[0] - ms[1]) <= 2, `Measure 1 "${m1}", Measure 2 "${m2}"`);
  const measured = ms.every((v) => v > 0);
  const setLatency = async (v) => {
    if (!has("Delay in milliseconds", "AXTextField")) { click("^Open settings$", "AXButton"); await sleep(800); click("^Audio$"); await sleep(800); }
    note("  " + ax("type", "Delay in milliseconds", v.toFixed(2)));
    click("^Use this value$", "AXButton");
    await sleep(1000);
    click("^Close settings$", "AXButton");
    await sleep(800);
  };
  click("^Close settings$", "AXButton");
  await sleep(800);

  // 2. Start of a take, and 2b. its head with sound already playing.
  {
    const before = wavs(proj);
    const c0 = Date.now();
    click(RECORD, "AXButton");
    await sleep(1000);
    const p0 = Date.now();
    const pl = play(join(FIX, "sine40.wav"));
    await sleep(4000);
    const s0 = Date.now();
    click(STOP, "AXButton");
    pl.stop();
    const f = await newTake(proj, before, "take");
    await sleep(1500);
    warning("take-start");
    const info = analyze("take", join(store(proj), f));
    const wall = (s0 - c0) / 1000;
    check("take-start", info.seconds >= wall - 0.3 && info.onset != null && info.onset >= 0.7, `take ${info.seconds.toFixed(3)} s for ${wall.toFixed(3)} s between clicks; tone (started ${((p0 - c0) / 1000).toFixed(2)} s after Record, plus player start-up) at ${info.onset} s in the take`);
    shot("After the start-of-take check");
  }
  {
    const before = wavs(proj);
    const pl = play(join(FIX, "sine40.wav"));
    await sleep(2500);
    const c0 = Date.now();
    click(RECORD, "AXButton");
    await sleep(3000);
    const s0 = Date.now();
    click(STOP, "AXButton");
    pl.stop();
    const f = await newTake(proj, before, "warm take");
    await sleep(1500);
    warning("take-head");
    const info = analyze("take", join(store(proj), f));
    const wall = (s0 - c0) / 1000;
    check("take-head", info.onset != null && info.onset <= 0.05 && info.seconds >= wall - 0.3, `tone playing before Record: take ${info.seconds.toFixed(3)} s for ${wall.toFixed(3)} s between clicks; tone present from ${info.onset} s (peak ${info.peak?.toFixed(3)}, dropouts ${info.glitches})`);
  }

  // 3. Punch into "silence" while "beat" plays; the clip's placement is read from the project.
  // A second, empty project keeps the beat lane at the top of the timeline, in view for the drag.
  proj = join(BASE, `punch-song-${Date.now() % 10000}`);
  mkdirSync(proj, { recursive: true });
  click("^NEW PROJECT", "AXButton");
  note("  " + ax("open", proj));
  await until(() => existsSync(join(proj, ".audiograph")), { timeout: 20000, label: "punch project folder" });
  await sleep(1500);
  note(`punch project ${proj}`);
  click("^OPEN AUDIO", "AXButton");
  note("  " + ax("open", join(FIX, "beat.wav")));
  await until(() => texts().split("\n").some((l) => l.trim() === "beat"), { label: "beat lane" });
  await sleep(1000);
  click("^OPEN AUDIO", "AXButton");
  note("  " + ax("open", join(FIX, "silence.wav")));
  await until(() => texts().split("\n").some((l) => l.trim() === "silence"), { label: "silence lane" });
  await sleep(1500);
  shot("Beat and silence loaded");
  // Drag a region across the middle of the beat lane (the lane's own geometry, from the tree).
  const geo = JSON.parse(execFileSync("osascript", ["-l", "JavaScript", "-e", `
    const p = Application("System Events").processes.whose({ name: { _beginsWith: "edytlab" } })[0];
    let name = null, spec = null, n = 0;
    function walk(e, d) { if (n++ > 6000 || d > 45 || (name && spec)) return;
      let r = ""; try { r = e.role(); } catch (_) {}
      let v = ""; try { v = String(e.attributes.byName(r === "AXStaticText" ? "AXValue" : "AXTitle").value() || ""); } catch (_) {}
      if (!name && r === "AXStaticText" && v.trim() === "beat") name = [...e.position(), ...e.size()];
      if (!spec && r === "AXButton" && v.trim() === "Spec") spec = [...e.position(), ...e.size()];
      let k = []; try { k = e.uiElements(); } catch (_) {} for (const c of k) walk(c, d + 1); }
    for (const w of p.windows()) walk(w, 0);
    JSON.stringify({ name, spec });`]).toString());
  note("lane geometry: " + JSON.stringify(geo));
  const left = geo.name[0] + 120, right = geo.spec[0] + geo.spec[2] + 60, y = Math.round(geo.name[1] + 40);
  const x1 = Math.round(left + (right - left) * 3 / 8), x2 = Math.round(left + (right - left) * 5 / 8);
  execFileSync("cliclick", [`dd:${x1},${y}`, `dm:${Math.round((x1 + x2) / 2)},${y}`, `dm:${x2},${y}`, `du:${x2},${y}`]);
  await sleep(800);
  shot("Region selected");
  const punchOnce = async (tag) => {
    const before = wavs(proj);
    click("^Punch in$", "AXButton");
    await until(() => has("^Start$", "AXButton"), { timeout: 10000, label: "punch panel" });
    note("  " + ax("popup", ".", "silence"));
    await sleep(500);
    shot(`Punch panel ${tag}`);
    click("^Start$", "AXButton");
    // A punch the app refuses (a dropout the system reported) ends this check, not the run (#1472).
    const f = await until(() => {
      const fresh = wavs(proj).filter((x) => !before.includes(x));
      if (fresh.length) return fresh[0];
      const refused = texts().split("\n").find((l) => /dropped out during the take/i.test(l));
      if (refused) throw Object.assign(new Error("REFUSED: " + refused.trim()), { refused: true });
      return false;
    }, { timeout: 30000, label: "punch take" });
    await sleep(3000);
    shot(`After the punch ${tag}`);
    return analyze("punchcheck", proj, join(FIX, "beat.wav"), f);
  };
  let al;
  if (measured) {
    al = await punchOnce("measured").catch((e) => {
      if (!/REFUSED/.test(e.message)) throw e;
      shot("Punch refused");
      try { click("^Dismiss error$", "AXButton"); } catch (_) {}
      return { error: e.message };
    });
    if (al.error) check("punch-alignment", false, `punch placed, but its clip could not be read: ${al.error}`); else check("punch-alignment", Math.abs(al.lag_ms) <= 2 && al.corr >= 0.9, `take span ${al.span}, lag ${al.lag_ms.toFixed(2)} ms, correlation ${al.corr.toFixed(4)}`);
  } else {
    const guess = 20;
    await setLatency(guess);
    const r1 = await punchOnce("manual-1");
    if (r1.error) throw new Error("punch clip: " + r1.error);
    const fixed = guess + r1.lag_ms;
    await setLatency(fixed);
    al = await punchOnce("manual-2");
    check("punch-alignment", Math.abs(al.lag_ms) <= 2 && al.corr >= 0.9, `MANUAL latency (Measure refused): first punch at ${guess} ms lagged ${r1.lag_ms.toFixed(2)} ms; second punch at ${fixed.toFixed(2)} ms: take span ${al.span}, lag ${al.lag_ms.toFixed(2)} ms, correlation ${al.corr.toFixed(4)}`);
  }

  // 4. Export Selection through the window: a save panel.
  {
    const stem = `export-${Date.now() % 10000}`;
    click("^Export Selection$", "AXButton");
    note("  " + ax("save", BASE, `${stem}.wav`));
    const out = await until(() => { const f = readdirSync(BASE).find((x) => x.startsWith(stem)); return f && statSync(join(BASE, f)).size > 100000 ? join(BASE, f) : false; }, { timeout: 60000, label: "export file" })
      .catch((e) => { note("files in " + BASE + ": " + readdirSync(BASE).join(", ")); throw e; });
    const info = analyze("take", out);
    check("export", statSync(out).size > 100000, `${out.split("/").pop()} ${statSync(out).size} bytes, ${info.seconds.toFixed(3)} s`);
    shot("After Export Selection");
  }

  // 5. A 30 s take with no gaps, then Save As into a new folder and open the copy.
  {
    const before = wavs(proj);
    const c0 = Date.now();
    click(RECORD, "AXButton");
    await sleep(500);
    const pl = play(join(FIX, "sine40.wav"));
    // A second recorder on the same loop, outside the app, to tell the rig's dropouts from the app's.
    let ref = null;
    try {
      execFileSync("sh", ["-c", "command -v sox"]);
      ref = spawn("sox", ["-q", "-t", "coreaudio", "BlackHole 2ch", "-c", "1", join(OUT, "long-take-reference.wav"), "trim", "0", String(LONG_SEC + 1)], { stdio: "ignore" });
    } catch { note("no sox on this machine: no reference recording"); }
    await sleep(LONG_SEC * 1000 + 1500);
    const s0 = Date.now();
    click(STOP, "AXButton");
    pl.stop();
    const f = await newTake(proj, before, "long take");
    await sleep(1500);
    warning("long-take");
    const info = analyze("take", join(store(proj), f));
    const wall = (s0 - c0) / 1000;
    const lost = /lost/i.test(texts());
    copyFileSync(join(store(proj), f), join(OUT, "long-take.wav"));
    if (ref) {
      await sleep(1000);
      try { const r = analyze("take", join(OUT, "long-take-reference.wav")); note(`reference recorder (sox, same loop, outside the app): ${r.tone_seconds?.toFixed(3)} s of tone, ${r.glitches} glitches at ${JSON.stringify(r.glitch_events ?? [])} s`); }
      catch (e) { note("reference recording unreadable: " + e.message.slice(0, 160)); }
    }
    if (info.glitches) note(`long take glitch events at ${JSON.stringify(info.glitch_events)} s (largest step ${info.worst_residual} of the tone's amplitude)`);
    check("long-take", info.glitches === 0 && info.tone_seconds >= LONG_SEC - 1 && info.seconds >= wall - 0.5 && !lost,
      `take ${info.seconds.toFixed(3)} s for ${wall.toFixed(3)} s between clicks, ${info.tone_seconds.toFixed(3)} s of tone, ${info.glitches} glitches, "lost" on screen: ${lost}`);
    shot("After the long take");
    const copy = join(BASE, `copy-${Date.now() % 10000}`);
    mkdirSync(copy, { recursive: true });
    click("^SAVE AS", "AXButton");
    note("  " + ax("open", copy));
    const ok = await until(() => wavs(copy).includes(f), { timeout: 60000, label: "copy" }).then(() => true, () => false);
    check("save-as", ok, `copy folder has the long take: ${ok}`);
    shot("After Save As");
    click("^OPEN PROJECT", "AXButton");
    note("  " + ax("open", proj));
    await sleep(3000);
  }

  // 6. Crash recovery: kill the app 30 s into a take; on reopening, Add it, then (second time) Discard it.
  for (const action of ["add", "discard"]) {
    const before = wavs(proj);
    click(RECORD, "AXButton");
    await sleep(800);
    const p2 = play(join(FIX, "sine40.wav"));
    let ref2 = null;
    try { execFileSync("sh", ["-c", "command -v sox"]); ref2 = spawn("sox", ["-q", "-t", "coreaudio", "BlackHole 2ch", "-c", "1", join(OUT, `crash-${action}-reference.wav`), "trim", "0", "31"], { stdio: "ignore" }); } catch {}
    await sleep(30000);
    try { execFileSync("pkill", ["-9", "-f", "/Applications/.*[.]app/Contents/MacOS/"]); } catch {}
    p2.stop();
    note(`${action}: killed the app mid-take`);
    await sleep(5000);
    await launch();
    if (!has("^Add to project$", "AXButton")) {
      // Reopen it from the start screen's Recent list, else through the folder chooser.
      try { click(esc(proj), "AXButton"); } catch (e) { note("  not in Recent: " + e.message.slice(0, 120)); click("^OPEN PROJECT", "AXButton"); note("  " + ax("open", proj)); }
    }
    await until(() => has("^Add to project$", "AXButton"), { timeout: 30000, label: "interrupted-take notice" })
      .catch((e) => { note("staging files: " + readdirSync(store(proj)).filter((x) => x.startsWith(".take")).join(", ")); throw e; });
    shot(`Interrupted take notice (${action})`);
    if (action === "add") {
      click("^Add to project$", "AXButton");
      const f = await newTake(proj, before, "recovered take");
      await sleep(1500);
      const info = analyze("take", join(store(proj), f));
      copyFileSync(join(store(proj), f), join(OUT, "crash-recovered.wav"));
      let refNote = "";
      if (ref2) { try { const r = analyze("take", join(OUT, "crash-add-reference.wav")); refNote = `; reference recorder outside the app: ${r.tone_seconds?.toFixed(3)} s of tone, ${r.glitches} glitches at ${JSON.stringify(r.glitch_events ?? [])} s`; } catch (e) { refNote = "; reference unreadable"; } }
      check("crash-add", info.seconds >= 25 && info.glitches === 0, `recovered ${f.slice(0, 12)}…: ${info.seconds.toFixed(3)} s, ${info.tone_seconds.toFixed(3)} s of tone, ${info.glitches} glitches${info.glitches ? ` at ${JSON.stringify(info.glitch_events)} s (largest step ${info.worst_residual} of the tone)` : ""}${refNote}`);
      shot("After Add to project");
    } else {
      const staged = () => readdirSync(store(proj)).filter((x) => x.startsWith(".take"));
      const n0 = staged().length;
      click("^Discard$");
      await sleep(1500);
      shot("Discard confirmation");
      if (has("^OK$", "AXButton")) click("^OK$", "AXButton");
      await sleep(2000);
      const gone = !has("^Add to project$", "AXButton") && staged().length < n0;
      check("crash-discard", gone, `notice gone and staging file deleted: ${gone} (staging files ${n0} -> ${staged().length})`);
      shot("After Discard");
    }
  }
}

const names = ["measure", "take-start", "take-head", "punch-alignment", "export", "long-take", "save-as", "crash-add", "crash-discard"];
try {
  await main();
} catch (e) {
  note("ERROR: " + (e.stack || e.message));
  results.error = e.message;
  shot("At the error");
  try { writeFileSync(join(OUT, "mac-ax-at-error.txt"), execFileSync("osascript", ["-l", "JavaScript", join(HERE, "ax-dump.js")]).toString()); } catch {}
}
results.finished = new Date().toISOString();
names.push(...Object.keys(results.checks).filter((n) => n.startsWith("rc-")));
results.passed = names.every((n) => results.checks[n]?.pass);
save();
note(`RESULT ${results.passed ? "PASS" : "FAIL"} (${names.filter((n) => results.checks[n]?.pass).length}/${names.length})`);
process.exit(results.passed ? 0 : 1);
