// Hosted-server load test (#1197): the phases in README.md, run as
// `node run.mjs all` or `node run.mjs full`. Results go to $OUT/load.jsonl.
import { execFileSync } from "node:child_process";
import { appendFileSync, mkdirSync, writeFileSync } from "node:fs";
import { signIn, cmd, cmdWait, upload, events } from "./load.mjs";
const RUN = process.env.RUN ?? Date.now().toString(36);
const N = Number(process.env.N ?? 20), AUDIO = process.env.AUDIO;
if (!AUDIO) throw new Error("set AUDIO to an audio file to upload (README.md)");
const OUT = process.env.OUT ?? "out";
const CONTAINER = process.env.CONTAINER ?? "edytlab-server";
mkdirSync(OUT, { recursive: true });
const log = (o) => { const l = JSON.stringify({ at: new Date().toISOString(), ...o }); console.log(l); appendFileSync(`${OUT}/load.jsonl`, l + "\n"); };
// Container memory and CPU, sampled each second while a phase runs.
const DOCKER = process.env.DOCKER ?? "/usr/bin/docker";
function sampler(phase) {
  const s = [];
  const take = () => {
    try {
      const t = execFileSync(DOCKER, ["stats", "--no-stream", "--format", "{{.MemUsage}}|{{.CPUPerc}}", CONTAINER], { encoding: "utf8" }).trim();
      const [mem, cpu] = t.split("|");
      s.push({ mem: mem.split(" / ")[0], cpu });
    } catch {
      // A missed sample only lowers the count.
    }
  };
  take();
  const timer = setInterval(take, 1000);
  return () => {
    clearInterval(timer);
    const mib = s.map((x) => { const m = /^(\d+(?:\.\d+)?)(GiB|MiB)$/.exec(x.mem.trim()); return m ? Number(m[1]) * (m[2] === "GiB" ? 1024 : 1) : 0; });
    const cpu = s.map((x) => Number.parseFloat(x.cpu));
    return { phase, samples: s.length, peakMiB: Math.round(Math.max(0, ...mib)), peakCpuPct: Math.max(0, ...cpu) };
  };
}
const stats = (xs) => { const a = [...xs].sort((p, q) => p - q); const q = (f) => a[Math.min(a.length - 1, Math.floor(f * a.length))]; return { n: a.length, p50: q(0.5), p95: q(0.95), max: a[a.length - 1] }; };
const count = (rs) => rs.reduce((m, r) => ((m[r.status] = (m[r.status] ?? 0) + 1), m), {});
async function setup(i, tag) {
  const u = await signIn(`${tag}${i}-${RUN}@load.test`);
  if (u.account?.status && u.account.status !== "active" && u.account.status !== "admitted") log({ note: "account", i, account: u.account });
  const p = await cmd(u, "create_project", { name: `Load ${tag}${i}` });
  if (p.status !== 200) throw new Error(`create ${p.status} ${JSON.stringify(p.body)}`);
  const o = await cmd(u, "open_project", { path: p.body.path });
  if (o.status !== 200) throw new Error(`open ${o.status} ${JSON.stringify(o.body)}`);
  // Subscribed once the project is open, as the page does: a stream opened on
  // an earlier workspace of the same person ends when open_project replaces it.
  u.ev = events(u);
  u.project = p.body.path;
  const path = await upload(u, AUDIO, `song-${i}.mp3`);
  const b = await cmdWait(u, u.ev, "batch_load", { paths: [path] });
  if (b.status !== 200) throw new Error(`load ${b.status} ${JSON.stringify(b.body)}`);
  return u;
}
async function render(u) { const h = await cmd(u, "get_session_head"); return cmdWait(u, u.ev, "render_preview", { node: h.body }); }
const phase = process.argv[2];
if (phase === "all") {
  // 1. N people sign in, make a project and import a 4.8-minute song, all at once.
  let stop = sampler("setup"); let t0 = performance.now();
  const users = await Promise.all(Array.from({ length: N }, (_, i) => setup(i, "a").then((u) => ((u.setupMs = Math.round(performance.now() - t0)), u))));
  log({ ...stop(), setupMs: stats(users.map((u) => u.setupMs)) });
  // 2. Everyone edits and renders at once (one track).
  stop = sampler("render-1-track");
  let rs = await Promise.all(users.map(async (u) => { await cmd(u, "set_track_gain", { track: 0, gainDb: -2 }); return render(u); }));
  log({ ...stop(), statuses: count(rs), ms: stats(rs.map((r) => r.ms)), errors: rs.filter((r) => r.status !== 200).map((r) => r.body).slice(0, 3) });
  // 3. Everyone makes it 8 tracks and renders at once.
  for (const u of users) for (let k = 0; k < 7; k++) await cmd(u, "duplicate_track", { track: 0 });
  stop = sampler("render-8-tracks");
  rs = await Promise.all(users.map(async (u) => { await cmd(u, "set_track_gain", { track: 0, gainDb: -3 }); return render(u); }));
  log({ ...stop(), statuses: count(rs), ms: stats(rs.map((r) => r.ms)), errors: rs.filter((r) => r.status !== 200).map((r) => r.body).slice(0, 3) });
  // 4. While those N sit idle, 5 more people arrive (the process holds 20 workspaces).
  stop = sampler("arrivals");
  const late = []; for (let i = 0; i < 5; i++) { try { late.push(await setup(i, "b")); } catch (e) { log({ arrival: i, error: String(e) }); } }
  const evicted = users.filter((u) => u.ev.seen.some((e) => /evict/i.test(e))).length;
  // An evicted person's next read: what does it answer?
  const back = await Promise.all(users.slice(0, 5).map((u) => cmd(u, "list_tracks")));
  log({ ...stop(), arrived: late.length, evictedNotices: evicted, firstFiveNextRead: back.map((r) => [r.status, typeof r.body === "string" ? r.body.slice(0, 120) : Array.isArray(r.body) ? `${r.body.length} tracks` : r.body?.error ?? "ok"]) });
  writeFileSync(`${OUT}/users.json`, JSON.stringify(users.map((u) => ({ email: u.email }))));
  for (const u of [...users, ...late]) u.ev.close();
  process.exit(0);
}
if (phase === "full") {
  // 5. Every one of 20 workspaces busy at the same moment (heavy renders queued behind
  // the one render slot), then person 21 tries to start.
  const users = await Promise.all(Array.from({ length: N }, (_, i) => setup(i, "c")));
  const TRACKS = Number(process.env.TRACKS ?? 32);
  await Promise.all(users.map(async (u) => { for (let k = 0; k < TRACKS - 1; k++) await cmd(u, "duplicate_track", { track: 0 }); }));
  const stop = sampler("full");
  const runs = users.map(async (u) => { await cmd(u, "set_track_gain", { track: 0, gainDb: -4 }); return render(u); });
  await new Promise((r) => setTimeout(r, Number(process.env.EXTRA_AFTER_MS ?? 4000)));
  const st = await Promise.all(users.map((u) => cmd(u, "workspace_status")));
  log({ note: "the 20 at that moment", open: st.filter((x) => x.body?.open).length, withJob: st.filter((x) => (x.body?.jobs ?? []).length > 0).length, renderLine: st[0].body?.renderLine });
  if (process.env.FULL_HOLD) writeFileSync(`${OUT}/full-now`, "1");
  const extra = await signIn(`c-extra-${RUN}@load.test`).catch((e) => ({ error: String(e) }));
  const tries = [];
  let late = null;
  if (!extra.error) {
    late = await cmd(extra, "create_project", { name: "Late" });
    tries.push({ cmd: "create_project", ...late });
    for (let k = 0; k < 3; k++) { tries.push({ cmd: "open_project", ...(await cmd(extra, "open_project", { path: late.body.path })) }); await new Promise((r) => setTimeout(r, 1000)); }
  }
  log({ note: "person 21 while all 20 are busy", signIn: extra.error ?? "ok", tries: tries.map((t) => ({ cmd: t.cmd, status: t.status, ms: t.ms, retryAfter: t.retryAfter, body: t.body })) });
  writeFileSync(`${OUT}/extra-cookie.txt`, extra.cookie ?? "");
  // Hold here so a browser can be pointed at the full server (FULL_HOLD seconds).
  if (process.env.FULL_HOLD) { writeFileSync(`${OUT}/full-now`, "1"); await new Promise((r) => setTimeout(r, 1000 * Number(process.env.FULL_HOLD))); }
  await new Promise((r) => setTimeout(r, 1500));
  log({ note: "after person 21 tried", evictedAmongThe20: users.filter((u) => u.ev.seen.some((e) => /evict/i.test(e))).map((u) => u.email.split("@")[0]) });
  const rs = await Promise.all(runs);
  log({ ...stop(), statuses: count(rs), ms: stats(rs.map((r) => r.ms)), errors: rs.filter((r) => r.status !== 200).map((r) => r.body).slice(0, 3) });
  let after = null;
  if (!extra.error) {
    const made = await cmd(extra, "create_project", { name: "Late" });
    after = made.status === 200 ? await cmd(extra, "open_project", { path: made.body.path }) : made;
  }
  log({ note: "person 21 once the renders finish", status: after?.status, body: after?.body });
  for (const u of users) u.ev.close();
  process.exit(0);
}
