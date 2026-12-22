// Demo, second half: the project Claude Code just edited through
// `edytlab-mcp`, opened in the window (marketing/studio/videos/edit-from-claude-code).
//
//   MCP_PROJECT=/home/dj/Music/vocal-demo RECORD=1 RECORD_AUDIO=demo.monitor \
//     SCREEN=3300x2200x24 GDK_SCALE=2 ./run-suite.sh 10-mcp-open
//
// The terminal half (../terminal/take.sh) is filmed first, with the window closed: the server
// holds the project's lock for as long as Claude Code runs it, so the
// project is opened here only after Claude Code has exited. No model is
// involved in this half: the provider is the keyless fake one.
import { assert, onboard, sleep, waitForWaveform } from "./helpers.mjs";
import { press, rest } from "./human.mjs";
import { stageWindow } from "./promo.mjs";
import { x } from "../native.mjs";

const PROJECT = process.env.MCP_PROJECT ?? "/home/dj/Music/vocal-demo";

const mcp = [
  {
    id: "10-mcp-open",
    area: "Demos",
    title: "Demo: the project Claude Code edited through edytlab-mcp, opened in the window",
    async run(ctx) {
      const { d } = ctx;
      await onboard(ctx);
      const { region } = await stageWindow(ctx);
      ctx.record({ region, fps: 30, crf: 18, preset: "ultrafast" });
      await sleep(3000);
      ctx.caption("Then open the project in edytlab.");
      await sleep(1500);
      await press(ctx, "[data-testid='empty-state-open-project-button']");
      // The folder picker is GTK's: type the path, as a person would.
      let dlg = "";
      await d.until(
        async () => {
          try {
            dlg = x("search", "--onlyvisible", "--name", "Open|Select|Folder|Project").split("\n").filter(Boolean)[0] ?? "";
          } catch {
            dlg = "";
          }
          return Boolean(dlg);
        },
        { timeout: 20000, label: "the folder picker" },
      );
      await sleep(900);
      x("key", "--window", dlg, "ctrl+l");
      await sleep(400);
      // GTK completes the path inline (here to ".audiograph/", the only
      // child): Delete drops that selected suffix, the first Return enters
      // the folder and the second, with the entry empty, presses Open.
      x("type", "--delay", "45", PROJECT + "/");
      await sleep(900);
      x("key", "Delete");
      await sleep(300);
      x("key", "Return");
      await sleep(1200);
      x("key", "Return");
      await d.until(async () => (await d.count("[data-testid='timeline-lane']")) >= 1, { timeout: 30000, label: "the project's lane" });
      await waitForWaveform(ctx);
      const tracks = await d.invoke("list_tracks").catch(() => null);
      ctx.note(`tracks: ${JSON.stringify(tracks)?.slice(0, 300)}`);
      ctx.caption("The fade is in the project.");
      await rest(ctx);
      await sleep(1500);
      await press(ctx, "[data-testid='render-preview-button']");
      await d.until(async () => /ready/i.test(await d.text("[data-testid='status-bar-state']")) && (await d.count("[data-testid='status-bar-mix-stale']")) === 0, {
        timeout: 60000,
        label: "the preview mix",
      });
      await d.until(async () => d.exec(() => { const b = document.querySelector("[data-testid='play-pause-button']"); return Boolean(b) && !b.disabled; }), { timeout: 30000, label: "Play to enable" });
      await press(ctx, "[data-testid='play-pause-button']");
      await sleep(5000);
      const playing = await d.exec(() => [...document.querySelectorAll("audio[data-mix-side]")].some((m) => !m.paused && m.currentTime > 1));
      assert(playing, "the mix is playing");
      await press(ctx, "[data-testid='play-pause-button']");
      ctx.caption("The edit was done on your computer.");
      await sleep(2500);
    },
  },
];

export default mcp;
