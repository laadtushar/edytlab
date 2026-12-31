// Free stand-in for Anthropic's Messages API, for the release check of the
// chat (no paid calls). Chat steps (requests that offer edytlab's tools) get
// a scripted two-step turn: a short note plus a `fade` call, then a final
// reply. Other requests (the mode classifier) get "general". GET /__log
// returns what each request carried, so the check can assert on the request
// rules shipped in v0.13.0: default model, no progress-updates field or beta
// header at a non-Anthropic address (#1440), cache_control on the last
// message block (#1438).
import { createServer } from "node:http";
const port = Number(process.env.STANDIN_PORT ?? 8799);
const log = [];
const NOTE = "Fading in the first second of track 0 now.";
const FINAL = "Done: track 0 now fades in over its first second.";
function lastBlockCached(messages) {
  const last = messages?.[messages.length - 1];
  const c = Array.isArray(last?.content) ? last.content[last.content.length - 1] : null;
  return !!c?.cache_control;
}
function send(res, j, content, stop) {
  const usage = { input_tokens: 10, output_tokens: 10 };
  const msg = { id: "msg_standin", type: "message", role: "assistant", model: j.model, content, stop_reason: stop, stop_sequence: null, usage };
  if (!j.stream) { res.writeHead(200, { "content-type": "application/json" }); return res.end(JSON.stringify(msg)); }
  res.writeHead(200, { "content-type": "text/event-stream", "cache-control": "no-cache" });
  const ev = (type, data) => res.write(`event: ${type}\ndata: ${JSON.stringify({ type, ...data })}\n\n`);
  ev("message_start", { message: { ...msg, content: [], stop_reason: null } });
  content.forEach((c, i) => {
    if (c.type === "text") {
      ev("content_block_start", { index: i, content_block: { type: "text", text: "" } });
      for (const p of c.text.match(/.{1,12}/gs)) ev("content_block_delta", { index: i, delta: { type: "text_delta", text: p } });
    } else {
      ev("content_block_start", { index: i, content_block: { type: "tool_use", id: c.id, name: c.name, input: {} } });
      ev("content_block_delta", { index: i, delta: { type: "input_json_delta", partial_json: JSON.stringify(c.input) } });
    }
    ev("content_block_stop", { index: i });
  });
  ev("message_delta", { delta: { stop_reason: stop, stop_sequence: null }, usage: { output_tokens: 10 } });
  ev("message_stop", {});
  res.end();
}
createServer((req, res) => {
  let body = "";
  req.on("data", (c) => (body += c));
  req.on("end", () => {
    if (req.url === "/__log") { res.writeHead(200, { "content-type": "application/json" }); return res.end(JSON.stringify(log)); }
    if (req.method !== "POST" || !req.url.includes("/v1/messages")) { res.writeHead(200, { "content-type": "application/json" }); return res.end('{"data":[]}'); }
    let j = {};
    try { j = JSON.parse(body || "{}"); } catch {}
    const tools = (j.tools ?? []).map((t) => t.name);
    const results = (j.messages ?? []).flatMap((m) => (Array.isArray(m.content) ? m.content : [])).filter((c) => c.type === "tool_result").length;
    log.push({
      url: req.url, model: j.model, tools: tools.length, offersFade: tools.includes("fade"),
      thinking: j.thinking ?? null, beta: req.headers["anthropic-beta"] ?? null,
      lastBlockCached: lastBlockCached(j.messages), toolResults: results,
    });
    if (!tools.length) return send(res, j, [{ type: "text", text: "general" }], "end_turn");
    if (tools.includes("edytlab_probe")) return send(res, j, [{ type: "tool_use", id: "toolu_probe", name: "edytlab_probe", input: { ok: true } }], "tool_use");
    if (results === 0) return send(res, j, [
      { type: "text", text: NOTE },
      { type: "tool_use", id: "toolu_standin_1", name: "fade", input: { track: 0, kind: "in", range: { start_sec: 0, end_sec: 1 } } },
    ], "tool_use");
    return send(res, j, [{ type: "text", text: FINAL }], "end_turn");
  });
}).listen(port, "127.0.0.1", () => console.log("stand-in anthropic on", port));
