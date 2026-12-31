// Release check of PR 1444: Ollama at the welcome, later Settings > Anthropic with a
// made-up key and the free stand-in, Save. Settings closes, the Welcome stays away,
// and one chat reaches the stand-in. No paid calls.
import { assert, head, waitForNewHead, onboard, sleep } from "./helpers.mjs";
import { askThrough, okBadges } from "./claude.mjs";
import { toolBadges } from "./agent.mjs";
const STANDIN = process.env.CLAUDE_PROXY ?? "http://127.0.0.1:8799";
export default [{
  id: "rc-switch-save",
  title: "Release check: switch from Ollama to Anthropic in Settings, save, chat",
  async run(ctx) {
    const { d } = ctx;
    await onboard(ctx);
    await d.click("[data-testid='open-settings-button']");
    await d.waitFor("[data-testid='settings']");
    await d.until(async () => d.exec(() => document.querySelector("[data-testid='settings-provider-ollama']")?.checked === true), { label: "Settings to show Ollama" });
    await d.click("[data-testid='settings-provider-anthropic']");
    await sleep(1500);
    await d.type("[data-testid='settings-key-input']", "sk-ant-standin-not-a-key");
    await d.exec(() => { const el = document.querySelector("[data-testid='settings-base-url-input']"); el.focus(); el.select(); });
    await d.type("[data-testid='settings-base-url-input']", STANDIN);
    await ctx.shot("Settings: Anthropic key typed after Ollama");
    await d.click("[data-testid='settings-save-button']");
    // With no Secret Service (this harness) the save falls back to the session
    // keyring and Settings holds a note until Continue, which runs the same onSaved.
    await d.until(async () => (await d.count("[data-testid='settings']")) === 0 || (await d.count("[data-testid='settings-continue-button']")) > 0, { timeout: 20000, label: "Save to finish" });
    if ((await d.count("[data-testid='settings-continue-button']")) > 0) {
      await ctx.shot("Saved to the session keyring: Continue");
      await d.click("[data-testid='settings-continue-button']");
    }
    await d.until(async () => (await d.count("[data-testid='settings']")) === 0, { timeout: 20000, label: "Settings to close after Save" });
    await sleep(2000);
    const welcome = await d.exec(() => [...document.querySelectorAll("h2")].some((h) => /Welcome/.test(h.innerText)));
    assert(!welcome && (await d.count("[data-testid='settings']")) === 0, "the Welcome came back after Save");
    assert(await d.invoke("has_api_key_for", { provider: "anthropic" }), "the key reached the keychain");
    await ctx.shot("After Save: no Welcome");
    const { openAudio, dismissKeychainNotice } = await import("./helpers.mjs");
    if ((await d.count("[data-testid='keychain-session-only']")) > 0) await dismissKeychainNotice(ctx);
    await openAudio(ctx, ctx.fixtures.music);
    const before = await head(ctx);
    await askThrough(ctx, "Fade in the first second of track 0.", "fade");
    await waitForNewHead(ctx, before);
    assert(okBadges(await toolBadges(ctx)).some((b) => /fade/i.test(b.text)), "fade ran");
    await ctx.shot("Chat on the stand-in after the switch");
    const chat = (await (await fetch(`${STANDIN}/__log`)).json()).filter((r) => r.tools > 0);
    assert(chat.length >= 2 && chat.every((r) => r.model === "claude-sonnet-5-6"), `chat reached the stand-in on Sonnet 5.6: ${JSON.stringify(chat).slice(0, 300)}`);
  },
}];
