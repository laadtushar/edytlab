// HTTP client for the hosted-server load test (#1197): one simulated person
// signs in through the Supabase stand-in, sends commands, uploads and waits
// for jobs on the event stream, as the browser page does. See README.md.
import { readFileSync } from "node:fs";
import { randomUUID } from "node:crypto";

const SITE = process.env.SITE ?? "https://localhost";
const STANDIN = process.env.STANDIN ?? "http://127.0.0.1:5390";

/** Signs `email` in through the stand-in's PKCE flow and the server's cookie. */
export async function signIn(email) {
  const v = randomUUID() + randomUUID();
  let r = await fetch(`${STANDIN}/auth/v1/otp?redirect_to=${encodeURIComponent(SITE + "/")}`, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ email, code_challenge: v, code_challenge_method: "plain" }) });
  if (!r.ok) throw new Error("otp " + r.status);
  const { link } = await (await fetch(`${STANDIN}/__test/link?email=${encodeURIComponent(email)}`)).json();
  const code = new URL(link).searchParams.get("code");
  r = await fetch(`${STANDIN}/auth/v1/token?grant_type=pkce`, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ auth_code: code, code_verifier: v }) });
  const { access_token } = await r.json();
  // All test sign-ins come from one address, and the server allows 20 a minute
  // per address: wait as told, as many people behind one address would.
  for (;;) {
    r = await fetch(`${SITE}/auth/session`, { method: "POST", headers: { authorization: `Bearer ${access_token}`, origin: SITE } });
    if (r.status !== 429) break;
    await new Promise((res) => setTimeout(res, 1000 * Number(r.headers.get("retry-after") ?? 5)));
  }
  if (r.status !== 204) throw new Error("session " + r.status + " " + (await r.text()));
  const cookie = r.headers.get("set-cookie").split(";")[0];
  const u = { email, cookie };
  u.account = await (await get(u, "/api/account")).json();
  return u;
}
/** A GET with the person's cookie. */
export function get(u, path) { return fetch(SITE + path, { headers: { cookie: u.cookie } }); }
/** One command; returns {status, body, ms, retryAfter}. */
export async function cmd(u, name, data = {}) {
  const t0 = performance.now();
  const r = await fetch(`${SITE}/api/cmd/${name}`, { method: "POST", headers: { cookie: u.cookie, origin: SITE, "content-type": "application/json", ...(u.project ? { "x-edytlab-project": u.project } : {}) }, body: JSON.stringify(data) });
  const text = await r.text(); let body = text; try { body = JSON.parse(text); } catch {}
  return { status: r.status, body, ms: Math.round(performance.now() - t0), retryAfter: r.headers.get("retry-after") };
}
/** Uploads a file into the open project; returns its stored path. */
export async function upload(u, file, name) {
  const r = await fetch(`${SITE}/api/uploads/${encodeURIComponent(name)}`, { method: "PUT", headers: { cookie: u.cookie, origin: SITE, "content-type": "audio/mpeg" }, body: readFileSync(file) });
  if (!r.ok) throw new Error("upload " + r.status + " " + (await r.text()));
  return (await r.json()).path;
}
/** Opens /api/events and resolves job://done payloads by job id. */
export function events(u) {
  const done = new Map(), waiters = new Map(), seen = [];
  const ctl = new AbortController();
  void (async () => {
    try {
      const r = await fetch(SITE + "/api/events", { headers: { cookie: u.cookie, accept: "text/event-stream" }, signal: ctl.signal });
      u.eventsStatus = r.status;
      const dec = new TextDecoder(); let buf = "";
      for await (const chunk of r.body) {
        buf += dec.decode(chunk, { stream: true });
        let i;
        while ((i = buf.indexOf("\n\n")) >= 0) {
          const block = buf.slice(0, i); buf = buf.slice(i + 2);
          let ev = "message", data = "";
          for (const line of block.split("\n")) { if (line.startsWith("event:")) ev = line.slice(6).trim(); else if (line.startsWith("data:")) data += line.slice(5).trim(); }
          seen.push(ev);
          if (ev === "job://done") { const p = JSON.parse(data); done.set(p.job, p); waiters.get(p.job)?.(p); }
        }
      }
      u.eventsEnded = true;
    } catch (e) { u.eventsError = String(e); }
  })();
  return {
    seen,
    close: () => ctl.abort(),
    wait: (job) => done.has(job) ? Promise.resolve(done.get(job)) : new Promise((res) => waiters.set(job, res)),
  };
}
/** A command whose 202 job is waited for; returns {status, body, ms}. If the
 * job leaves workspace_status's list and no job://done came within 10 s, the
 * event was lost: reported as status "lost". */
export async function cmdWait(u, ev, name, data = {}) {
  const t0 = performance.now();
  const r = await cmd(u, name, data);
  if (r.status !== 202) return r;
  const job = r.body.job;
  let goneAt = 0;
  const poll = (async () => {
    for (;;) {
      await new Promise((res) => setTimeout(res, 2000));
      const s = await cmd(u, "workspace_status");
      const listed = s.status === 200 && (s.body.jobs ?? []).some((j) => j.job === job);
      if (listed) goneAt = 0; else if (!goneAt) goneAt = performance.now();
      else if (performance.now() - goneAt > 10000) return { lost: true, status: s.status, seen: ev.seen.slice(-5), eventsError: u.eventsError ?? null, eventsEnded: u.eventsEnded ?? false };
    }
  })();
  const p = await Promise.race([ev.wait(job), poll]);
  if (p.lost) return { status: "lost", body: p, ms: Math.round(performance.now() - t0), job: true };
  return { status: p.error ? p.status : 200, body: p.error ?? p.result, ms: Math.round(performance.now() - t0), job: true };
}
