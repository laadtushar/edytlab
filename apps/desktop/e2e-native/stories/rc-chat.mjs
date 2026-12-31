// Release check of the chat against the free stand-in (standin-anthropic.mjs),
// no paid calls. Fresh profile: onboard Anthropic with a dummy key and the
// stand-in as base URL, ask for a fade, and check the outcome in the app and
// the requests the app sent.
import { assert, head, waitForNewHead } from "./helpers.mjs";
import { onboardClaude, askThrough, okBadges, lastReply } from "./claude.mjs";
import { toolBadges } from "./agent.mjs";
const STANDIN = process.env.CLAUDE_PROXY ?? "http://127.0.0.1:8799";
export default [{
  id: "rc-chat-standin",
  title: "Release check: chat on the free stand-in",
  async run(ctx) {
    await onboardClaude(ctx, { key: "sk-ant-standin-not-a-key" });
    await ctx.d.until(async () => (await ctx.d.count("[data-testid='settings']")) === 0, { timeout: 60000, label: "the welcome to close" });
    const { openAudio, dismissKeychainNotice } = await import("./helpers.mjs");
    await dismissKeychainNotice(ctx);
    await openAudio(ctx, ctx.fixtures.music);
    const before = await head(ctx);
    await askThrough(ctx, "Fade in the first second of track 0.", "fade");
    await waitForNewHead(ctx, before);
    const badges = await toolBadges(ctx);
    assert(okBadges(badges).some((b) => /fade/i.test(b.text)), `fade ran: ${JSON.stringify(badges)}`);
    const text = await ctx.d.exec(() => [...document.querySelectorAll("[data-testid='message-bubble'][data-role='assistant']")].map((e) => e.innerText).join("\n---\n"));
    assert(!/now\.Done/.test(text), `note and reply run together: ${JSON.stringify(text)}`);
    await ctx.shot("Chat on the stand-in: note, fade card, reply");
    const log = await (await fetch(`${STANDIN}/__log`)).json();
    const chat = log.filter((r) => r.tools > 0);
    ctx.note(`stand-in requests: ${JSON.stringify(log)}`);
    assert(chat.length >= 2, `two chat steps reached the stand-in (${chat.length})`);
    assert(chat.every((r) => r.model === "claude-sonnet-5-6"), `default model is Sonnet 5.6: ${chat.map((r) => r.model)}`);
    assert(chat.every((r) => !r.thinking?.display && !r.beta), "no progress-updates field or beta header at a non-Anthropic address (#1440)");
    assert(chat.every((r) => r.lastBlockCached), "the last message block carries cache_control (#1438)");
  },
}];
