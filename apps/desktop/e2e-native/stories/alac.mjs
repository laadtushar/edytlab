// Demo: an Apple Lossless file dragged from a file manager into the app on
// Linux opens and plays (marketing/studio/videos/apple-lossless-on-linux).
//
//   RECORD=1 RECORD_AUDIO=demo.monitor SCREEN=3300x2200x24 GDK_SCALE=2 \
//     ./run-suite.sh 9-alac
//
// No model is involved: a drop loads through `batch_load` (App.tsx
// `loadFiles`), so the provider is the keyless fake one and the take costs
// nothing. Captions follow marketing/README.md "Evergreen media rules" and
// the brief's claims.md: "Apple Lossless", never bare "M4A".
//
// The drag is a real XDND drag: pcmanfm is the drag source, and xdotool
// holds the button down while the pointer travels into the app's window.
import { execFileSync, spawn, spawnSync } from "node:child_process";
import { mkdirSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { x } from "../native.mjs";
import { assert, onboard, sleep, waitForWaveform } from "./helpers.mjs";
import { origin, press, rest } from "./human.mjs";
import { stageWindow } from "./promo.mjs";

const HANDS = 1.25;
const LISTEN = 1;

/** Glide the held pointer from `a` to `b` (screen px), as a hand drags. */
async function drag(a, b) {
  x("mousemove", String(a.x), String(a.y));
  await sleep(500);
  x("mousedown", "1");
  await sleep(350);
  const steps = 40;
  for (let i = 1; i <= steps; i++) {
    const progress = i / steps;
    const eased = progress < 0.5 ? 4 * progress ** 3 : 1 - (-2 * progress + 2) ** 3 / 2;
    x("mousemove", String(Math.round(a.x + (b.x - a.x) * eased)), String(Math.round(a.y + (b.y - a.y) * eased)));
    await sleep(25);
  }
  await sleep(500);
  x("mouseup", "1");
}

const alac = [
  {
    id: "9-alac-drop",
    area: "Demos",
    title: "Demo: an Apple Lossless file dragged in from the file manager opens and plays",
    async run(ctx) {
      const { d } = ctx;
      await onboard(ctx);
      // The library: one synthetic track, encoded to Apple Lossless.
      // A real person's Music folder (a temp path would show in the path bar),
      // and the file manager runs as that person: as root, pcmanfm shows a
      // warning sign in its toolbar.
      const music = "/home/dj/Music";
      rmSync(music, { recursive: true, force: true });
      mkdirSync(music, { recursive: true });
      const file = join(music, "midnight-drive.m4a");
      execFileSync("ffmpeg", ["-loglevel", "error", "-y", "-i", ctx.fixtures.midnightDrive, "-c:a", "alac", file]);
      const codec = execFileSync("ffprobe", ["-v", "error", "-select_streams", "a:0", "-show_entries", "stream=codec_name", "-of", "csv=p=0", file]).toString().trim();
      assert(codec === "alac", `the fixture is Apple Lossless (${codec})`);

      const { region, scale } = await stageWindow(ctx);
      const topLeft = await origin(ctx);
      const toScreen = (cssX, cssY) => ({ x: Math.round(topLeft.x + cssX * scale), y: Math.round(topLeft.y + cssY * scale) });

      // The file manager, over the right of the window, as on a desktop.
      const conf = "/home/dj/.config/pcmanfm/default";
      mkdirSync(conf, { recursive: true });
      writeFileSync(join(conf, "pcmanfm.conf"), "[ui]\nview_mode=icon\nshow_statusbar=1\nside_pane_mode=places\n[config]\nbm_open_method=0\n");
      execFileSync("chown", ["-R", "dj:dj", "/home/dj"]);
      const fm = spawn("runuser", ["-u", "dj", "--", "env", `DISPLAY=${process.env.DISPLAY ?? ":99"}`, "HOME=/home/dj", `GDK_SCALE=${process.env.GDK_SCALE ?? 1}`, "NO_AT_BRIDGE=1", "pcmanfm", "--no-desktop", music], { stdio: ["ignore", "ignore", "pipe"] });
      let fmErr = "";
      fm.stderr.on("data", (b) => (fmErr += b));
      try {
        let win = "";
        await d.until(
          () => {
            try {
              win = x("search", "--onlyvisible", "--name", "^Music$").split("\n").filter(Boolean)[0] ?? "";
            } catch {
              win = "";
            }
            return Boolean(win);
          },
          { timeout: 20000, label: `the file manager window (${fmErr.slice(0, 200)})` },
        );
        const fmAt = toScreen(Number(process.env.FM_X ?? 980), Number(process.env.FM_Y ?? 120));
        x("windowsize", win, String(Math.round(560 * scale)), String(Math.round(400 * scale)));
        x("windowmove", win, String(fmAt.x), String(fmAt.y));
        x("windowactivate", win);
        await sleep(1500);
        // Where the file's icon is: the first item of the icon view, past
        // the Places pane (measured on a scale-2 dry run; FM_ICON overrides).
        const [ix, iy] = (process.env.FM_ICON ?? "205,125").split(",").map(Number);
        const geo = Object.fromEntries(
          x("getwindowgeometry", "--shell", win)
            .split("\n")
            .map((l) => l.split("="))
            .map(([k, v]) => [k, Number(v)]),
        );
        const icon = { x: geo.X + Math.round(ix * scale), y: geo.Y + Math.round(iy * scale) };
        if (process.env.ALAC_DRY) {
          ctx.shotNative(`layout: file manager at ${geo.X},${geo.Y}, icon aimed at ${icon.x},${icon.y}`);
          x("mousemove", String(icon.x), String(icon.y));
          await sleep(400);
          ctx.shotNative("pointer on the icon");
        }

        ctx.record({ region, fps: 30, crf: 18, preset: "ultrafast" });
        // ffmpeg opens PulseAudio first and takes a second or two to film:
        // nothing shown before its first frame is in the take.
        await sleep(3000);
        ctx.pace(HANDS);
        ctx.caption("You ripped your CDs to Apple Lossless.");
        await sleep(2800);
        ctx.caption("Then you moved to Linux.");
        await sleep(1800);
        await drag(icon, toScreen(420, 520));
        await d.until(async () => (await d.count("[data-testid='timeline-lane']")) >= 1, { timeout: 30000, label: "the dropped file's lane" });
        await waitForWaveform(ctx);
        const tracks = await d.invoke("list_tracks").catch(() => null);
        ctx.note(`tracks after the drop: ${JSON.stringify(tracks)?.slice(0, 300)}`);
        // The file manager steps aside once the file is in.
        await sleep(800);
        x("windowminimize", win);
        ctx.caption("It just opens.");
        await rest(ctx);
        await sleep(1200);
        // Play: the first press renders the mix, then it plays.
        await press(ctx, "[data-testid='render-preview-button']");
        await d.until(async () => /ready/i.test(await d.text("[data-testid='status-bar-state']")) && (await d.count("[data-testid='status-bar-mix-stale']")) === 0, {
          timeout: 60000,
          label: "the preview mix",
        });
        await d.until(() => d.exec(() => { const b = document.querySelector("[data-testid='play-pause-button']"); return Boolean(b) && !b.disabled; }), { timeout: 30000, label: "Play to enable" });
        const err = await d.exec(() => [...document.querySelectorAll("audio[data-mix-side]")].map((m) => m.error?.code ?? 0));
        ctx.note(`mix player errors before Play: ${JSON.stringify(err)}`);
        ctx.pace(LISTEN);
        await press(ctx, "[data-testid='play-pause-button']");
        await sleep(9000);
        const playing = await d.exec(() => [...document.querySelectorAll("audio[data-mix-side]")].some((m) => !m.paused && m.currentTime > 1));
        assert(playing, "the mix is playing");
        await press(ctx, "[data-testid='play-pause-button']");
        await sleep(800);
      } finally {
        fm.kill();
        spawnSync("pkill", ["-u", "dj", "-x", "pcmanfm"]);
      }
    },
  },
];

export default alac;
