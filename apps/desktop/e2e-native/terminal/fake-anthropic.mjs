// Scripted Anthropic Messages API for a free dummy run of Claude Code.
// Requests that offer the edytlab MCP tools get the scripted turns, chosen
// by how many tool results the conversation already holds; any other
// request (titles, summaries) gets a short text reply.
import { createServer } from "node:http";
const port = Number(process.env.PORT ?? 8787);
const log = [];
const turns = [
  { tool: "mcp__edytlab__list_session", input: { what: "tracks" }, text: "I'll check the project's tracks first." },
  { tool: "mcp__edytlab__fade", input: { track: 0, kind: "in", range: { start_sec: 0, end_sec: 1 } }, text: "Track 0 is \"vocal\". Adding the fade-in." },
  { text: "Done. Track 0, \"vocal\", now fades in over its first second (0.00-1.00 s, linear). It's one step in the project's history, so you can undo it in edytlab." },
];
function sse(res, events) {
  res.writeHead(200, { "content-type": "text/event-stream", "cache-control": "no-cache" });
  for (const [type, data] of events) res.write(`event: ${type}\ndata: ${JSON.stringify({ type, ...data })}\n\n`);
  res.end();
}
function reply(res, turn, model, stream) {
  const content = [];
  if (turn.text) content.push({ type: "text", text: turn.text });
  if (turn.tool) content.push({ type: "tool_use", id: "toolu_fake_" + Date.now(), name: turn.tool, input: turn.input });
  const stop = turn.tool ? "tool_use" : "end_turn";
  const usage = { input_tokens: 10, output_tokens: 10 };
  if (!stream) {
    res.writeHead(200, { "content-type": "application/json" });
    return res.end(JSON.stringify({ id: "msg_fake", type: "message", role: "assistant", model, content, stop_reason: stop, stop_sequence: null, usage }));
  }
  const ev = [["message_start", { message: { id: "msg_fake", type: "message", role: "assistant", model, content: [], stop_reason: null, stop_sequence: null, usage } }]];
  content.forEach((c, i) => {
    if (c.type === "text") {
      ev.push(["content_block_start", { index: i, content_block: { type: "text", text: "" } }]);
      for (const piece of c.text.match(/.{1,12}/gs)) ev.push(["content_block_delta", { index: i, delta: { type: "text_delta", text: piece } }]);
    } else {
      ev.push(["content_block_start", { index: i, content_block: { type: "tool_use", id: c.id, name: c.name, input: {} } }]);
      ev.push(["content_block_delta", { index: i, delta: { type: "input_json_delta", partial_json: JSON.stringify(c.input) } }]);
    }
    ev.push(["content_block_stop", { index: i }]);
  });
  ev.push(["message_delta", { delta: { stop_reason: stop, stop_sequence: null }, usage: { output_tokens: 10 } }]);
  ev.push(["message_stop", {}]);
  sse(res, ev);
}
createServer((req, res) => {
  let body = "";
  req.on("data", (c) => (body += c));
  req.on("end", () => {
    let j = {};
    try { j = JSON.parse(body || "{}"); } catch {}
    log.push({ method: req.method, url: req.url, tools: (j.tools ?? []).map((t) => t.name).filter((n) => n.startsWith("mcp__")).length, model: j.model });
    if (req.url === "/__log") { res.writeHead(200, { "content-type": "application/json" }); return res.end(JSON.stringify(log)); }
    if (req.method !== "POST" || !req.url.startsWith("/v1/messages")) { res.writeHead(200, { "content-type": "application/json" }); return res.end("{}"); }
    if (req.url.includes("count_tokens")) { res.writeHead(200, { "content-type": "application/json" }); return res.end('{"input_tokens":10}'); }
    const hasEdytlab = (j.tools ?? []).some((t) => (t.name ?? "").startsWith("mcp__edytlab__"));
    if (!hasEdytlab) return reply(res, { text: "Fade in vocal" }, j.model, j.stream);
    const results = (j.messages ?? []).flatMap((m) => (Array.isArray(m.content) ? m.content : [])).filter((c) => c.type === "tool_result").length;
    reply(res, turns[Math.min(results, turns.length - 1)], j.model, j.stream);
  });
}).listen(port, "127.0.0.1", () => console.log("fake anthropic on", port));
