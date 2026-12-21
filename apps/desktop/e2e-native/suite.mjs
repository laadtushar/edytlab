// Runs every user story against the real desktop binary and writes
// screenshots, results.json and an HTML report to $OUT.
//
//   node suite.mjs [story-id-substring ...]
//
// $OUT is out-dir.mjs's: unset, a checked owner-only folder per user in the
// temp folder, the same every run.
//
// A story that talks to a model also leaves $OUT/shots/<id>-tool-calls.json:
// every turn's tool calls, with their arguments and the result the model
// read (tool-calls.mjs). A failing story's notes name it.
//
// Each story group starts the app fresh (a new HOME, so a first launch),
// except where a story is about what survives a restart.
import { execFileSync, spawn, spawnSync } from "node:child_process";
import { copyFileSync, existsSync, mkdirSync, openSync, readFileSync, writeFileSync } from "node:fs";
import { basename, dirname, join } from "node:path";
import { Driver } from "./webdriver.mjs";
import { outDir } from "./out-dir.mjs";
import { chooseThrough, screenshotRoot } from "./native.mjs";
import { writeFixtures } from "./fixtures.mjs";
import { stories } from "./stories/index.mjs";
import { fakeSource, markSources, proxySource, recordStory } from "./tool-calls.mjs";

const APP = process.env.APP ?? "/home/user/edytlab/target/debug/edytlab-desktop";
const OUT = outDir();

// Tauri finds a build's resources (templates/, bundled-skills/) beside the
// binary only when the binary sits in a cargo output folder: <x>/target/<profile>
// (or target/<triple>/<profile>) with a .cargo-lock in it (tauri-utils,
// platform.rs). Built with CARGO_TARGET_DIR in a folder not called "target",
// or copied out of its folder, the app starts without them: the template
// picker is empty and "3-template" fails. Say so before the run, not after.
{
  const appDir = dirname(APP);
  const parts = appDir.split("/");
  const inTarget = parts.at(-2) === "target" || parts.at(-3) === "target";
  if (!existsSync(join(appDir, "templates")) || !inTarget || !existsSync(join(appDir, ".cargo-lock"))) {
    console.warn(
      `warning: ${APP} is not in a cargo <...>/target/<profile> folder with .cargo-lock and templates/ beside it, ` +
        "so the app will not find its templates and 3-template will fail. For a build made with another " +
        "CARGO_TARGET_DIR, copy the binary, .cargo-lock, templates/ and bundled-skills/ into <dir>/target/debug/. " +
        "(Ignore this for an installed package, whose resources are in ../lib/edytlab.)",
    );
  }
}
const LLM = "http://127.0.0.1:11434";
// Where a story's tool calls are read from once it ends: the scripted model
// always (it is simply absent under LLM=real), and claude-proxy.mjs when the
// Claude stories are registered. See tool-calls.mjs for why those two.
const toolCallSources = [fakeSource(LLM), ...(process.env.ANTHROPIC_E2E_KEY ? [proxySource(process.env.CLAUDE_PROXY ?? "http://127.0.0.1:8788")] : [])];
const only = process.argv.slice(2);
mkdirSync(join(OUT, "shots"), { recursive: true });
const fixtures = writeFixtures(join(OUT, "fixtures"));

function freshEnv(home, keepKeyring) {
  const env = { ...process.env, OUT };
  if (home) env.E2E_HOME = home;
  if (keepKeyring) env.KEEP_KEYRING = "1";
  const usedHome = execFileSync(new URL("./run-env.sh", import.meta.url).pathname, { env }).toString().trim();
  return { home: usedHome };
}

async function boot(home, keepKeyring) {
  const used = freshEnv(home, keepKeyring);
  const d = await Driver.start({ application: APP });
  await d.waitFor("[data-testid='status-bar']", { timeout: 30000 });
  return { d, ...used };
}

// LLM=real runs against a real model on :11434, which cannot be scripted:
// scripting is a no-op there and the request log is empty.
const REAL_LLM = process.env.LLM === "real";
async function script(turns) {
  if (REAL_LLM) return;
  await fetch(`${LLM}/__script`, { method: "POST", body: JSON.stringify(turns) });
}
async function llmRequests() {
  if (REAL_LLM) return [];
  return (await fetch(`${LLM}/__requests`)).json();
}

// RECORD=1: a story may call ctx.record() to film the screen from that
// point on (after onboarding, so no key field is ever on film). ffmpeg
// grabs the virtual display; the file lands in $OUT/videos.
function screenSize() {
  try {
    const out = execFileSync("xdpyinfo", ["-display", ":99"]).toString();
    return /dimensions:\s+(\d+x\d+)/.exec(out)?.[1] ?? "1440x900";
  } catch {
    return "1440x900";
  }
}

// A chat error that says the account cannot make the request (Anthropic's
// "usage limits" and "credit balance is too low") says nothing about the
// app. Such a story is "blocked", not "failed", so a run that hit the limit
// is not read as a regression, and is run again once the limit lifts.
const BLOCKED_BY = /usage limits|credit balance/i;

const results = [];
for (const story of stories) {
  if (only.length && !only.some((o) => story.id.includes(o))) continue;
  const result = { id: story.id, area: story.area, title: story.title, steps: [], status: "pass" };
  const started = Date.now();
  let toolCallMarks = null;
  let session;
  let recorder = null;
  let recordedFrom = 0;
  try {
    session = await boot(story.home);
    // After the boot, not before: run-env.sh starts the scripted model afresh
    // with every boot, which empties its request log.
    toolCallMarks = await markSources(toolCallSources);
    const ctx = {
      d: session.d,
      home: session.home,
      fixtures,
      out: OUT,
      /** Click `selector`, then answer the native chooser it opens. */
      chooseThrough: (selector, answer, opts) =>
        chooseThrough(ctx.d, selector, answer, {
          shotDialog: opts?.shot === false ? undefined : () => ctx.shotNative(opts?.caption ?? "The native file chooser"),
        }),
      script,
      llmRequests,
      /** Film the screen from now until the story ends (RECORD=1 only).
       *
       * `opts.region` ({ x, y, w, h }, screen pixels) films only that
       * rectangle, `opts.fps` sets the grab rate (15 by default) and
       * `opts.crf` and `opts.preset` the encode.
       *
       * RECORD_AUDIO names a PulseAudio source (the monitor of the sink
       * the app plays into, such as `demo.monitor`) to record with it.
       * Both inputs then keep their wall-clock timestamps (`-copyts`):
       * ffmpeg otherwise starts each input at zero on its own, which put
       * the sound a second and a half ahead of the picture.
       * make-demo-videos.mjs lines them up. */
      record(opts = {}) {
        if (!process.env.RECORD || recorder) return;
        mkdirSync(join(OUT, "videos"), { recursive: true });
        const audio = process.env.RECORD_AUDIO;
        const file = `videos/${story.id}.${audio ? "mkv" : "mp4"}`;
        // `region` films a rectangle of the screen (the page alone, without
        // the title bar, at the device scale the app runs at) instead of all
        // of it; `fps` is the grab rate. ffmpeg's own log, with the count of
        // frames it had to repeat or drop, is kept beside the file.
        const { region, fps = 15, crf = audio ? 20 : 28, preset = "veryfast" } = opts;
        const size = region ? `${region.w}x${region.h}` : screenSize();
        const input = region ? `:99+${region.x},${region.y}` : ":99";
        const args = ["-y", "-loglevel", region ? "info" : "error"];
        if (audio) args.push("-copyts");
        // x11grab hands every frame over in a MIT-SHM segment from a pool
        // that grows to the longest the input queue has ever been and never
        // shrinks, and the X server maps each segment too. Shared memory
        // cannot be reclaimed or swapped, so a queue of 1024 frames of a
        // scale-2 page (3200x2000x4 = 25.6 MB each) could pin 26 GB: on a
        // loaded machine the encoder fell 14 s behind, the pool passed
        // 10 GB, the app stopped answering WebDriver and the OOM killer
        // took Xvfb. The queue is bounded by bytes instead (RECORD_QUEUE_MB,
        // 1024 by default: 40 frames at scale 2, the 1024 cap at scale 1);
        // an encoder further behind than that makes ffmpeg log dropped
        // frames, which the frame-health check catches, not a hung run.
        const [gw, gh] = size.split("x").map(Number);
        const queueFrames = Math.max(8, Math.min(1024, Math.floor((Number(process.env.RECORD_QUEUE_MB ?? 1024) * 2 ** 20) / (gw * gh * 4))));
        // The sound is opened first. ffmpeg opens its inputs one after the
        // other and starts reading only once all are open, and PulseAudio
        // takes over a second to open: with x11grab first, its clock ran on
        // meanwhile and the first 2 s of every take were lost (60 frames,
        // logged as dropped). The output keeps video as stream 0.
        if (audio) args.push("-thread_queue_size", "1024", "-f", "pulse", "-fragment_size", "3840", "-i", audio);
        args.push("-thread_queue_size", String(queueFrames), "-f", "x11grab", "-video_size", size, "-framerate", String(fps), "-i", input);
        args.push("-c:v", "libx264", "-preset", preset, "-crf", String(crf), "-pix_fmt", "yuv420p");
        if (audio) args.push("-c:a", "pcm_s16le");
        args.push(join(OUT, file));
        const log = region ? openSync(join(OUT, `${file}.log`), "w") : "ignore";
        recorder = spawn("ffmpeg", args, { stdio: ["pipe", "ignore", log] });
        result.video = file;
        result.captions = [];
        result.paces = [];
        recordedFrom = Date.now();
      },
      /** A step caption for the recording, at the current moment. `at` is
       * the wall clock, which a recording with audio is aligned on. */
      caption(text) {
        if (recorder) result.captions.push({ t: (Date.now() - recordedFrom) / 1000, at: Date.now(), text });
      },
      /** From now on, play the recording back at `speed`: 1 while there is
       * something to hear, faster while waiting on the model. */
      pace(speed) {
        if (recorder) result.paces.push({ t: (Date.now() - recordedFrom) / 1000, at: Date.now(), speed });
      },
      /** Quit and start again. `keepKeyring` keeps the keychain, as a
       * real restart does; HOME is kept unless another is given. */
      boot: async (home, { keepKeyring = true } = {}) => {
        await session.d.quit();
        session = await boot(home ?? session.home, keepKeyring);
        ctx.d = session.d;
        return session.d;
      },
      async shot(caption) {
        const n = String(result.steps.length + 1).padStart(2, "0");
        const file = `shots/${story.id}-${n}.png`;
        await ctx.d.screenshot(join(OUT, file));
        result.steps.push({ caption, file });
      },
      /** A screenshot of the whole screen, for native windows. */
      async shotNative(caption) {
        const n = String(result.steps.length + 1).padStart(2, "0");
        const file = `shots/${story.id}-${n}.png`;
        screenshotRoot(join(OUT, file));
        result.steps.push({ caption, file });
      },
      note(text) {
        result.steps.push({ caption: text });
      },
    };
    await story.run(ctx);
  } catch (e) {
    result.status = BLOCKED_BY.test(String(e?.message ?? e)) ? "blocked" : "fail";
    result.error = String(e.stack ?? e).slice(0, 1500);
    try {
      const file = `shots/${story.id}-fail.png`;
      await session?.d.screenshot(join(OUT, file));
      result.steps.push({ caption: "at failure", file });
    } catch {}
    // Evidence for a failure the story cannot explain, such as the WebDriver
    // socket closing: which processes were still alive, and this story's
    // tauri-driver log (it carries the app's stderr), which the next story's
    // boot would otherwise overwrite. Names are matched exactly, never by
    // command line; `comm` is cut at 15 characters, hence "WebKitWebProces".
    try {
      const alive = ["edytlab-desktop", "WebKitWebDriver", "WebKitWebProces", "tauri-driver"]
        .map((n) => `${n} ${spawnSync("pgrep", ["-x", n]).status === 0 ? "up" : "down"}`)
        .join(", ");
      result.steps.push({ caption: `processes at failure: ${alive}` });
      const log = join(OUT, "tauri-driver.log");
      if (existsSync(log)) {
        const file = `shots/${story.id}-driver.log`;
        copyFileSync(log, join(OUT, file));
        result.steps.push({ caption: "tauri-driver log at failure", file });
      }
    } catch {}
  } finally {
    if (recorder) {
      // A moment of the end state, then let ffmpeg finish the file.
      await new Promise((r) => setTimeout(r, 1500));
      const done = new Promise((r) => recorder.on("exit", r));
      recorder.stdin.write("q");
      recorder.stdin.end();
      await Promise.race([done, new Promise((r) => setTimeout(r, 10000))]);
    }
    await session?.d.quit();
  }
  // What the model called and was told back, kept with the screenshots. A
  // failing story's notes name the file; a story that never asked a model
  // anything leaves nothing. This does not throw.
  if (toolCallMarks) {
    const toolCalls = await recordStory({ out: OUT, id: story.id, sources: toolCallSources, marks: toolCallMarks, failed: result.status !== "pass" });
    if (toolCalls?.file) result.toolCalls = toolCalls.file;
    if (toolCalls?.note) result.steps.push({ caption: toolCalls.note });
  }
  result.ms = Date.now() - started;
  // A passing recording is kept aside with its captions: a later failing
  // run of the same story rewrites videos/<id>.mp4, and a demo that
  // worked must not be lost to one that did not.
  if (result.status === "pass" && result.video && existsSync(join(OUT, result.video))) {
    mkdirSync(join(OUT, "videos", "passed"), { recursive: true });
    copyFileSync(join(OUT, result.video), join(OUT, "videos", "passed", basename(result.video)));
    writeFileSync(join(OUT, "videos", "passed", `${story.id}.json`), JSON.stringify(result, null, 2));
  }
  results.push(result);
  console.log(`${result.status.toUpperCase()} ${story.id} (${result.ms} ms)${result.error ? `\n  ${result.error.split("\n")[0]}` : ""}`);
}

// Accumulate across runs, keyed by story id: a run of a few stories updates
// those and keeps the rest, so the report covers everything run so far.
let previous = [];
try {
  previous = JSON.parse(readFileSync(join(OUT, "results.json"), "utf8"));
} catch {}
const ran = new Set(results.map((r) => r.id));
const merged = [...previous.filter((r) => !ran.has(r.id)), ...results];
writeFileSync(join(OUT, "results.json"), JSON.stringify(merged, null, 2));
const passed = results.filter((r) => r.status === "pass").length;
const blocked = results.filter((r) => r.status === "blocked").map((r) => r.id);
console.log(`\n${passed}/${results.length} stories passed this run (${merged.length} recorded)`);
if (blocked.length) {
  console.log(`${blocked.length} BLOCKED by a usage limit or credit balance, not failed (run them again once it lifts): ${blocked.join(", ")}`);
}
