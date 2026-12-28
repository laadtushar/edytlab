// Outside uptime check for the hosted server (#1197): a Cloudflare Worker on a
// Cron Trigger fetches the server's /healthz every 5 minutes from Cloudflare's
// network, and mails the owner through Resend when it stops answering and
// again when it is back. Free plan: one of the account's 5 Cron Triggers,
// 288 runs a day (of 100,000), at most one KV write per change of state.
// The mail names only the host, what failed and when; never a user or a path.

const DOWN_AFTER = 2; // failed checks in a row before mailing "down"
const RESEND_URL = "https://api.resend.com/emails";

export default {
  async scheduled(event, env, ctx) {
    ctx.waitUntil(check(env, event.scheduledTime));
  },
};

export async function check(env, now) {
  const url = new URL(env.HEALTH_URL);
  const result = await probe(url);
  const was = (await env.STATE.get("state", "json")) ?? { down: false, fails: 0 };
  let next = was;
  if (result.ok) {
    if (was.down) {
      const mins = Math.round((now - was.since) / 60000);
      await mail(env, `edytlab: ${url.host} is back up`,
        `${url.host}/healthz answers again (${iso(now)}), after about ${mins} minutes down.`);
    }
    if (was.down || was.fails) next = { down: false, fails: 0 };
  } else {
    // Once down, stay as is: no KV write per failed check while it is down.
    const fails = was.down ? was.fails : (was.fails ?? 0) + 1;
    next = { down: was.down, fails, since: was.since ?? now };
    if (!was.down && fails >= DOWN_AFTER) {
      next.down = true;
      await mail(env, `edytlab: ${url.host} is not answering`,
        `${url.host}/healthz failed ${fails} checks in a row, 5 minutes apart, since ${iso(next.since)}.\n` +
        `Last result: ${result.why}.\nYou will get one more mail when it answers again.\n` +
        `On the server: cd /srv/edytlab/app && sudo docker compose ps`);
    }
  }
  if (JSON.stringify(next) !== JSON.stringify(was)) await env.STATE.put("state", JSON.stringify(next));
  return { ok: result.ok, why: result.why, state: next };
}

async function probe(url) {
  try {
    const res = await fetch(url, { redirect: "manual", signal: AbortSignal.timeout(10000),
                                   headers: { "user-agent": "edytlab-uptime" } });
    // The server answers 204 with no body.
    return res.status === 204 ? { ok: true, why: "204" } : { ok: false, why: `HTTP ${res.status}` };
  } catch (e) {
    return { ok: false, why: e?.name === "TimeoutError" ? "no answer in 10 s" : "could not connect" };
  }
}

async function mail(env, subject, text) {
  // The key goes to this fixed address only (the test script edits a copy).
  const res = await fetch(RESEND_URL, {
    method: "POST",
    headers: { authorization: `Bearer ${env.RESEND_API_KEY}`, "content-type": "application/json" },
    body: JSON.stringify({ from: env.ALERT_FROM, to: [env.ALERT_TO], subject, text }),
  });
  // A failed mail throws, so the run shows as failed in the Worker's logs and
  // the state is not saved: the next run tries the mail again.
  if (!res.ok) throw new Error(`Resend answered ${res.status}`);
}

const iso = (t) => new Date(t).toISOString().replace(/\.\d+Z$/, "Z");
