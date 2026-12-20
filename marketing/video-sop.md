# Video SOP: how every edytlab marketing video is made

The procedure for every demo, reel, launch cut, feature short and tutorial. The reasons, sources and the ideas list are in [`video-research-2026.md`](video-research-2026.md). The rules this SOP enforces and does not repeat: [`README.md`](README.md) "Evergreen media rules" and "The accuracy rules", [`brand-voice.md`](brand-voice.md), and `docs/agents/website.md` "Videos". Where this file and those disagree, those win; fix this file.

## Who decides

| Decision | Owner | Agent |
|---|---|---|
| Which ideas get made, and in what order | decides | proposes from the research file's list |
| A first-person line, the founder's face or voice, a hook that speaks for the owner | decides, or records it | never writes one as fact |
| The narration voice for the series, and whether a cut has a voice at all | picks from 2-3 samples | makes the samples |
| Any music that is not synthesised or cut from the app's own fixtures | decides (licence) | defaults to none |
| Spend: ElevenLabs credits over 10,000 in a month; model spend over the story's `BUDGET_USD` | approves | stays under, reports usage |
| Remotion Free License eligibility (individual or a team of three or fewer) | confirms once, and before any Remotion upgrade | re-reads the licence before upgrading |
| Listening sign-off of every cut (the agent cannot hear) | signs off | measures |
| Posting, the subreddit, the posting copy, AI-voice disclosure in a post | does it | drafts the copy in `social-kit/` |
| Everything else: footage, edit, motion, captions, mix, QC, site copy, archive | reviews the PR | does it |

## Where a video lives

- One folder per video: `marketing/studio/videos/<slug>/` with `brief.md`, `claims.md` (the claim ledger), `script.md`, and the take notes. Finished files go to `marketing/studio/out/<slug>/` (`<slug>-<aspect>.mp4`, `.srt`, `-contact.png`, `picture-only/`).
- The edit is one standalone Remotion project, `marketing/studio/` (outside the pnpm workspace, `pnpm install --ignore-workspace`), seeded from `marketing/promo-v0.7.0/remotion/src` (camera, layout, safe-zone check, brand tokens, components) without the release-specific cuts. Until it exists, its creation is its own PR, done before the first redo. Do not edit `promo-v0.7.0/` in place: its `out/` is the record of a release.
- Audio, QC and caption tools stay Python: `launch-video/tools/audio.py` (mix, two-pass loudness, true peak measured on the final AAC), `launch-video/tools/sfx.py`, `launch-video/tools/verify.py`, `reels/tools/detect_captions.py`, `reels/tools/sheet.py`. They need Python 3.12 (`audioop`): `python3.12`.
- `launch-video/tools/engine.py` and `reels/tools/render.py` are frozen: only for rebuilding archived cuts.

## Stages

Each stage ends with its done-criterion true. Do not start the next stage before it is.

### 1. Brief

Write `brief.md`: the idea's number from the research file, the one message, the audience, the platforms with frame and length (research file section 7), the hook line, the footage it needs (have / new story / owner), the call to action, voice or no voice.

**Done when:** the owner has approved the brief in the PR or issue, and every platform row names an aspect and a maximum length.

### 2. Script and claim ledger

Write `script.md` as a shot table (time, footage source, on-screen words, voice line, sound) and `claims.md`: one row per claim on screen or in the voice, naming where it is true (a doc, a test, a command, the take itself). Then:

- Words on screen: two lines at most, 42 characters per line, at most 20 characters per second on screen.
- Voice: at most 2.4 words per second of the voice window (2.2 for a calm read), ending 0.3 s before the app's own sound.
- Run the evergreen check on the script and ledger (stage 7, command C1).

**Done when:** every on-screen word and voice line has a ledger row, C1 prints nothing, and no claim depends on what a detector or model reported (key, tempo, loudness, a parameter it chose).

### 3. Record

Footage is the real app with the real model. Follow `docs/agents/website.md` "Recording in a Linux cloud session" (packages, `tauri-driver` 2.1.0, `pnpm tauri build --debug --no-bundle` into a folder named `target`, the PulseAudio `demo` sink, one `claude-proxy.mjs` with `BUDGET_USD` per story). On top of that, for every new story in `apps/desktop/e2e-native/stories/`:

- Scale 2 and a fixed page size: stage the window as `stories/promo.mjs` `stageWindow()` does, and record only the page: `ctx.record({ region, fps: 30, crf: 18, preset: "ultrafast" })`.
- 30 fps at least. Try 60 when the take allows; keep it only if the ffmpeg log beside the file shows under 1 % duplicated or dropped frames.
- Prompts follow the evergreen rules (ask for "a sentence or two", give the numbers yourself, one request per step).
- Synthetic, realistic fixture data only; never a real artist, track or person.
- Cursor: until the recorder logs pointer positions and passes `-draw_mouse 0` (research file section 3; a separate PR in `suite.mjs` and `stories/human.mjs`), the filmed pointer stays; do not zoom so far that its pixels show.

```bash
cd apps/desktop/e2e-native
OUT=<run> APP=<binary> ANTHROPIC_E2E_KEY=<key> RECORD=1 RECORD_AUDIO=demo.monitor ./run-suite.sh <story-id>
grep -E "dup=|drop=" <run>/videos/<story-id>.*.log | tail -1     # frame health
curl -s http://127.0.0.1:8788/__usage > <run>/usage-<story-id>.json  # before killing the proxy
```

For a website demo also run `DEST=website/public/demos OUT=<run> ONLY=<slug> node make-demo-videos.mjs`.

**Done when:** the story passed (a failing story is never footage), duplicated plus dropped frames are under 1 %, a frame of every take shows the status-bar version under the `MASK` box, the cost is saved, and `grep -rn "sk-ant-\|sk_" <run>` finds nothing.

### 4. Edit and motion

In `marketing/studio/`:

```bash
pnpm install --ignore-workspace
export REMOTION_BROWSER_EXECUTABLE=/opt/pw-browsers/chromium_headless_shell-1243/chrome-headless-shell-linux64/chrome-headless-shell
node scripts/stills.ts <Comp> work/stills 0.5 3 <more seconds>   # look at these before any full render
tools/build.sh <Comp>                                             # silent render, cues, .srt
```

The motion kit (research file 2d), checked on stills:

- Hook words on screen by 0.5 s; the product by 3 s.
- One feature per video; no hard cut inside it; between features a 0.3-0.5 s dissolve or a match move.
- Camera: to the action only (composer, chip, waveform), at most two zoom levels per shot, never past one output pixel per source pixel. `<CameraMotionBlur shutterAngle={180} samples={6}>` only around camera moves.
- Springs with under 3 % overshoot for chips and the camera; easing curves only for fades.
- 3D tilt at most 8°, one axis, hook and end card only; no continuous rotation.
- Every app shot carries the honesty note ("real app · real Claude" at most; no model name), and every sped-up stretch an "N× speed" badge.
- Master at 60 fps when the footage is 30 fps or better, else 30 fps.

**Done when:** a still at each shot's midpoint and each title has been looked at, the safe-zone check (`SafeCheck.tsx`) passed for every layout, and the silent render exists for each aspect.

### 5. Narrate (only if the brief has a voice)

ElevenLabs on the owner's Starter plan (commercial licence; free-plan clips in `archive/` are never reused). Either route:

- ElevenLabs MCP: `creative_list_voices` to pick the voice id (never from memory), `creative_generate_speech` per line, `account_get_usage` before and after.
- API: `set -a; . <env file>; set +a; python3.12 -I marketing/launch-video/tools/narrate.py gen <lines.json> <work dir> 3` then `narrate.py pick`; the key stays in the environment.

Rules: one voice for the series; speed 0.9-1.1; no SSML breaks (pauses by punctuation); at most one delivery tag; three takes per line; record the voice id, model, settings and characters used in the take notes, never in the media.

**Done when:** every line's chosen take fits its window (`speech_end` at least 0.3 s before the next app sound), "edytlab" is said as "edit lab", and the month's usage is written in the take notes.

### 6. Mix

```bash
python3.12 -I marketing/launch-video/tools/sfx.py <work>/sfx      # synthesised whoosh, tick, chime
python3.12 -I marketing/launch-video/tools/audio.py mix <cues.json> <silent.mp4> <final.mp4> [--narration <narr.json>]
python3.12 -I marketing/launch-video/tools/mksrt.py <cues.json> <final.srt>
```

The app's own playback is the hero sound and is never sped up; UI sounds sit low; a voice ducks everything else by at least 12 dB; no third-party music unless the owner chose it.

**Done when:** the final AAC file measures as in stage 7, C2.

### 7. QC: measurable checks

Run all of them on every finished file. A failure sends the file back to the stage that made it.

| # | Check | Pass |
|---|---|---|
| Q1 | Container | H.264 High, yuv420p, AAC 48 kHz stereo (`ffprobe`) |
| Q2 | Frame and length | the brief's frame exactly; length within the platform's maximum (research file 7) |
| Q3 | Loudness (C2) | -14.0 ± 0.5 LUFS integrated, true peak ≤ -1.0 dBTP, measured on the final file |
| Q4 | Safe zone | the build's assertion passed: 9:16 words inside x 65-1015, y 269-1248 of 1080x1920 (x 120-960 for added text in the reels) |
| Q5 | Contrast | every text colour ≥ 4.5:1 on its background (the build's token check) |
| Q6 | Caption timing | ≤ 2 lines, ≤ 42 characters a line, ≤ 20 characters per second, from the `.srt` |
| Q7 | Hook | first words on screen by 0.5 s; app footage by 3 s (stills at 0.5 and 3 s) |
| Q8 | Flashes | no element flashes more than 3 times in any second (WCAG 2.3.1) |
| Q9 | Evergreen (C1) | prints nothing for the script, ledger, `.srt` and on-screen text |
| Q10 | Claims | every line of the `.srt` and every voice line maps to a `claims.md` row |
| Q11 | Footage health | dup + drop under 1 % (stage 3); version masked in every take |
| Q12 | Secrets | `grep -rn "sk-ant-\|sk_" marketing/studio <run>` finds nothing new |
| Q13 | Looked at | a contact sheet of at least 16 frames per file, every frame inspected |
| Q14 | Listened to | the owner's sign-off in the PR (the agent cannot listen) |

```bash
# C1: evergreen check (run on text files: script, ledger, .srt, the edit's word lists)
grep -nEi "\bv?[0-9]+\.[0-9]+\.[0-9]+\b|\b[0-9]+ (tools|commands|crates|providers|models|languages)\b|claude-[a-z0-9-]+|\b(opus|sonnet|haiku|fable)\b|\b-?[0-9.]+ ?(lufs|dbtp|bpm|hz|khz)\b|\b[A-G](#|b)? ?(major|minor)\b|unsigned" <files>
# C2: loudness of the final file
ffmpeg -nostats -i <final.mp4> -af ebur128=peak=true -f null - 2>&1 | grep -A12 Summary | grep -E "I:|Peak:"
# Q1/Q2
ffprobe -v error -show_entries stream=codec_name,profile,pix_fmt,width,height,r_frame_rate,sample_rate,channels -show_entries format=duration -of compact <final.mp4>
# Q13: a 16-frame contact sheet (the studio's tools/sheet.py once it exists; reels/tools/sheet.py reads only the demo videos)
ffmpeg -v error -i <final.mp4> -vf "fps=16/<seconds>,scale=480:-1,tile=4x4" -frames:v 1 <final>-contact.png
# Q7: stills at the hook times
for t in 0.5 3; do ffmpeg -v error -ss $t -i <final.mp4> -frames:v 1 <final>-$t.png; done
```

A C1 hit is allowed only where the ledger says why (a fixture's own tempo, "synthetic 124 BPM loop", is stable).

**Done when:** Q1-Q13 pass and are listed with their numbers in the PR body; Q14 is requested from the owner.

### 8. Publish

- Site: copy the plain cut byte for byte to `website/public/videos/<slug>.mp4`, take the poster (`posterAt`), convert the `.srt` for a 16:9 video (`lib/srt-to-vtt.ts`), add or update the `lib/videos.ts` entry (`seconds`, size, `moments` from the cue file), give the watch page a `PAGE_UPDATED` date, then in `website/`: `pnpm test`, `pnpm typecheck`, `pnpm build`. Never copy a narrated file whose voice is not on the paid plan.
- Demos: `website/lib/demos.ts` and every hand-written duration listed in `docs/agents/website.md` "Videos".
- Posting copy: `marketing/social-kit/` (one message per post, `brand-voice.md`); Product Hunt takes a public YouTube link.
- Squash-merge the PR when green (`CLAUDE.md`); the owner posts.

**Done when:** the PR is merged green and the site's `/videos/<slug>` plays the new file.

### 9. Archive the old cuts

In the same PR that replaces a file, move every video, caption, contact sheet, cue, poster and timing file it replaces to `marketing/archive/<kind>/<date>-<reason>/` (layout in `archive/README.md`), and update that README's tree and the folder's own README (status note at the top, the table of files). Nothing is deleted. Run the Staleness sweep items for "A demo re-recorded, or a reel or the launch video re-cut" (`CLAUDE.md`).

**Done when:** `git status` shows each replaced file as a rename into `archive/`, and `grep -rn "<old file name>" marketing website docs` finds only archive references.

## Per-video checklist (copy into the PR body)

```
- [ ] 1 brief approved by the owner
- [ ] 2 script + claims.md; C1 clean
- [ ] 3 footage: story passed, dup+drop <1 %, version masked, cost saved, no key on disk
- [ ] 4 stills looked at; safe zone passed; silent renders
- [ ] 5 narration (or "no voice"): takes fit, usage noted
- [ ] 6 mix
- [ ] 7 Q1-Q13 with numbers; Q14 requested
- [ ] 8 site copy + tests + build; social copy
- [ ] 9 old files moved to archive/, READMEs updated
```
