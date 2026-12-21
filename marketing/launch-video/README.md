# edytlab launch video: index

> **Licence.** Everything under `marketing/archive/launch-video/2026-10-26-evergreen/narration-old-takes/` (it was `out/narration/`) was generated with ElevenLabs ([elevenlabs.io](https://elevenlabs.io)) on its free plan, and ElevenLabs' terms apply to it: "The free plan does not include a commercial license and cannot be used for any commercial purpose", and a published piece must credit "elevenlabs.io" or "11.ai" in its title ([source](https://elevenlabs.io/docs/help-center/legal/can-i-publish-the-content-i-generate-on-the-platform)). Those clips belong to the earlier narrated cuts, which are kept only in [`../archive/`](../archive/README.md) (below); `tools/narrate.py` rebuilds clips from `out/narration/*/lines_*.json` on a paid plan. The cuts that are published here (`out/launch-linkedin.mp4`, `out/launch-reddit.mp4`, `out/launch-instagram.mp4`) and the masters in `out/picture-only/` contain only the app recordings from `website/public/demos/` and sounds synthesised in code (`tools/sfx.py`), with no ElevenLabs audio, and are covered by the MIT licence. The `-narrated` cuts and `out/narration/` (2026-12-20) add a voice generated on the owner's Starter plan, which includes a commercial licence.

> **Status, 2026-12-20 (later): narrated cuts are back.** `out/launch-{linkedin,reddit,instagram}-narrated.mp4` carry a voice-over written for today's re-cut and generated with ElevenLabs on the owner's **Starter** plan, which includes a commercial licence (no free-plan credit line is needed for these files). Voice Roger (`CwhRBWXzGAHq8TQ4Fs17`, premade), model `eleven_v4`, one take per line, through the ElevenLabs MCP connector; 736 characters for these cuts and the narrated reels together. The lines, start times and the clip each uses are in `out/narration/narr_{li,rd,ig}.json` (the `text` field is the line as sent), the clips next to them. They say nothing a release changes, keep the "Hear it" window silent (the app's own playback plays there), say the product name as "Edit Lab" so the voice reads it as two words, and avoid the first person (the LinkedIn hook is "An audio editor you talk to.", not "I built ..."). The voice is synthetic: disclose it where a platform asks for AI-generated audio to be labelled. Mixed with `tools/audio.py mix ... --narration` onto the `picture-only` masters: -13.9 to -14.0 LUFS, true peak -1.1 to -1.6 dBTP on the finished files. Nobody has listened to them yet.

> **Status, 2026-12-20: re-cut from the re-recorded demos.** The three DJ demos were recorded again with real Claude on the released app (`website/public/demos/`, `marketing/reels/README.md`, PR #1103) and the three plain cuts were rebuilt from them: every shot keeps its meaning (describe it, a tool call, what it changed, the blend, hear it, export, two more jobs) but is cut at the same moment of the new footage, and the callouts were re-placed and re-worded to what the new takes show (the reply to step 2 no longer says "tempo matched", so that callout now points at the request; the export step shows the tool calls that run, not the reply, which recites loudness readings). The earlier cuts, from the recordings of 2026-10-26, are in [`marketing/archive/launch-video/2026-10-27-evergreen/`](../archive/README.md), with the site's old copy. **Narrated files are out of date**: no narrated launch cut was published (there is no ElevenLabs key), and the clips and lines in `marketing/archive/launch-video/2026-10-26-evergreen/narration-old-takes/` were written for takes two generations old; the narrated reels and narrated demos (`marketing/archive/reels/`, `marketing/archive/demos-narration/`) are likewise for older footage. Re-write the lines before re-narrating.
>
> **Status, 2026-10-26: re-cut from new recordings, made to stay true.** The three DJ demos were recorded again with the real model on the released app (`website/public/demos/`, `marketing/reels/README.md`), and the three cuts were rebuilt from them (`tools/launch.py`, `tools/assemble.sh`). **Nothing on screen or in the captions states anything that changes with a release**: no version number (the recordings carry a box over the status bar's version), no tool count (the how-it-works card says "Deterministic tools"), no model or provider names, no signing status, and no analysis reading (a key, a beat time, a confidence) is called out; the callouts only say what the shot shows ("A real tool call", "Three edits, one request"). The rules are in [`marketing/README.md`](../README.md), "Evergreen media rules"; keep to them when you re-cut. The cuts before this one (they said "94 tools", named a development build, showed the old demos' replies and called out a 200 Hz high-pass and a -13.9 LUFS reading) are in [`marketing/archive/launch-video/2026-10-26-evergreen/`](../archive/README.md), with the old script and README text and the ElevenLabs clips written for the old takes.

One launch video, cut three ways, built from the three real demo recordings in `website/public/demos/` (no simulated UI) with code-driven
motion design (kinetic titles, camera zooms onto the agent's chat and the waveform, animated callouts, one brand motion kit).

- `research.md`: the research, every claim with its page, quoted line and status, plus section M on motion design and what was learned from whom.
- `script.md`: the master script (scene by scene), the three platform cuts, and the **claim ledger** (every claim in the video and where it is true).
- `out/`: the videos, captions, contact sheets, picture-only masters and narration clips. `tools/`: the code that renders them. `work/` is a scratch directory the tools create (cue files, the synthesised sounds, QC stills); it is not committed.

## Read this first: ElevenLabs

**Current narration (2026-12-20):** generated on the owner's Starter plan, which includes a commercial licence, so the free-plan rules below do not apply to `out/narration/` or the `-narrated` cuts; disclose the synthetic voice where a platform requires it. The rest of this section is history: it applies to the old free-plan clips in `marketing/archive/`.

The old clips (now in the archive) used a voice generated on ElevenLabs' **free plan**. ElevenLabs' terms
(<https://elevenlabs.io/docs/help-center/legal/can-i-publish-the-content-i-generate-on-the-platform>): "The free plan does not include a
commercial license and cannot be used for any commercial purpose." and "you must attribute it to ElevenLabs by including "elevenlabs.io" or
"11.ai" in the title". So, when a narrated cut comes back:

- Put **elevenlabs.io** (or 11.ai) in the title or first line of any post that uses a file with that voice.
- Whether promoting a free, open-source project is a "commercial purpose" is for the owner or ElevenLabs to say; this folder cannot settle it.
  The safe routes: post the plain files (they contain **no** ElevenLabs audio), credit as above, or regenerate the lines on a paid plan
  (`tools/narrate.py gen`, about 700 characters per cut).
- Voice: Roger (`CwhRBWXzGAHq8TQ4Fs17`), model `eleven_v4`, stability 0.5, similarity 0.75, `mp3_44100_128`.

## The files (`out/`)

All H.264 High, yuv420p, 30 fps, with AAC 48 kHz stereo, normalised to -14 LUFS (measured -13.9 to -14.0) with the true peak under -1 dBTP (measured on the finished AAC files with ebur128: `tools/audio.py` re-encodes until the file itself, not just its source, is under -1 dBTP). The plain cuts carry no voice and the on-screen text tells the story; the `-narrated` twins add the voice-over (status note at the top). Each cut has an `.srt` and one contact sheet.

| File | Platform | Frame | Length | Size | Loudness | What it is |
|---|---|---|---|---|---|---|
| `launch-linkedin.mp4` | LinkedIn feed | 1:1, 1080x1080 | 59.4 s | 8.3 MB | -14.0 LUFS / -1.2 dBTP | Master cut: founder hook, the chores, six numbered steps on real footage (the real audio), two more jobs, how it works, end card (no limits slide since 2026-10-24) |
| `launch-reddit.mp4` | Reddit video post | 16:9, 1920x1080 | 53.8 s | 10.3 MB | -14.0 LUFS / -1.2 dBTP | Understated cut: plain first line, real recording from 4 s, no hook, how it works, end card = GitHub address (no limits slide since 2026-10-24) |
| `launch-instagram.mp4` | Instagram Reels | 9:16, 1080x1920 | 31.1 s | 5.1 MB | -13.9 LUFS / -1.5 dBTP | Short cut: hook in frame 3, five steps, real audio, end card; every word inside Meta's safe zone |
| `launch-linkedin-narrated.mp4` | LinkedIn feed | 1:1, 1080x1080 | 59.4 s | 8.7 MB | -14.0 LUFS / -1.1 dBTP | The master cut with the voice-over (Starter plan, commercial licence) |
| `launch-reddit-narrated.mp4` | Reddit video post | 16:9, 1920x1080 | 53.8 s | 11 MB | -13.9 LUFS / -1.1 dBTP | The Reddit cut with the voice-over |
| `launch-instagram-narrated.mp4` | Instagram Reels | 9:16, 1080x1920 | 31.1 s | 5.2 MB | -13.9 LUFS / -1.6 dBTP | The short cut with the voice-over |
| `launch-{linkedin,reddit,instagram}.srt` | | | | | | The burned-in words as captions (titles, lists, end card) |
| `launch-{linkedin,reddit,instagram}-contact.png` | | | | | | 16-25 frames across the cut (inspected, see "Checks") |
| `picture-only/launch-*-picture-only.mp4` | | | 22.7 MB in all | | no audio | The picture with no sound at all: re-mix it with your own voice or music (below) |
| `narration/` | | | | | | The voice-over clips of the narrated cuts and `narr_{li,rd,ig}.json` (start, clip, gain, tempo and the line's text). The clips of the old takes are in `marketing/archive/launch-video/2026-10-26-evergreen/narration-old-takes/` |

Sound in the cuts: the recording's own audio (only the "Hear it" playback is audible; it is the real playback of the app, in real
time, and the shot starts 0.25 s before the sound does and ends inside it), plus three synthesised UI sounds at low level (a soft whoosh on scene changes, a tick when a callout lands, a chime under the wordmark),
made in code by `tools/sfx.py`: no samples, no licence, no ElevenLabs audio. The earlier cuts, `launch-*-narrated.mp4` among them, are in [`marketing/archive/`](../archive/README.md), for reference only.

## The cuts, in one line each (full scene tables in `script.md`)

- **LinkedIn 59 s:** hook (0-3.4) -> chores (3.4-9.9) -> 1 describe it, 2 the agent calls a tool, 3 it reports what changed, 4 the blend, 5 hear it (real audio), 6 master and export (9.9-41.8) -> two more jobs (41.8-47.6) -> how it works (47.6-54.2) -> end card (54.2-59.4).
- **Reddit 54 s:** plain first line (0-4.2) -> the same six steps (4.0-35.9) -> two more jobs (35.9-41.7) -> how it works (41.7-48.3) -> end card with the GitHub address (48.3-53.8).
- **Instagram 31 s:** hook (0-2.3) -> five steps incl. real audio (2.2-25.6) -> end card (25.6-31.1).

## Platform choices, and why (details and citations in `research.md`)

- **LinkedIn, 1:1:** LinkedIn lists 1:1, 4:5, 9:16 and 16:9 as supported; most viewers are on phones and muted ("Think like a silent film director: a large
  portion of LinkedIn members will watch your ad with the sound off." / "Consider burning in video subtitles." LinkedIn video ad tips), so the words are burned in; a square fills more
  of a phone feed than a 16:9 strip; the chat panel is near-square, so zooms fill the frame. No LinkedIn source prefers 1:1 over 4:5 for organic video: a judgement call.
- **Reddit, 16:9, understated:** Reddit's own creative study (as summarised by ppc.land) favours things shown "in their natural setting" over
  "a high-budget product shot"; overlay text and captions helped. Reddit's and every subreddit's own rules could not be read from here (all unverified).
- **Instagram, 9:16, 31 s:** "Make sure the first 3 seconds of your reel are engaging, so that people don't move on." (Instagram for Creators FAQ); Meta's published safe zone is "at least 14% of
  the top, 35% of the bottom, and 6% on each side" free of text and logos (an **ad** rule, the strictest published). Every word the cut adds sits in x 120-960 and y 269-1248: Meta's top and bottom, and the reels' 120 px at each side (the right edge is where Reels, Shorts and TikTok put their buttons). `engine.py` asserts it for every title, chip, list, note and card line when the cut is built; the recording and the progress line carry no words and may use the rest.

## Motion design: what was learned from whom (full table with quoted lines: `research.md`, section M)

| Technique in the cut | Learned from |
|---|---|
| Enter on emphasized decelerate `cubic-bezier(0.05, 0.7, 0.1, 1)`, leave on emphasized accelerate `(0.3, 0, 0.8, 0.15)`, standard `(0.2, 0, 0, 1)`; duration grows with distance | Material Components motion docs <https://github.com/material-components/material-components-android/blob/master/docs/theming/Motion.md> |
| Camera moves on easeInOutCubic ("By default, property tweens use easeInOutCubic as the timing function."); springs follow Hooke's law | Motion Canvas <https://motioncanvas.io/docs/tweening/> |
| Damped spring (zeta 0.78) for chips: "To disable the default bounce, increase the damping parameter." | Remotion <https://www.remotion.dev/docs/spring> |
| Zoom to where the action is ("focuses on the areas where clicks occurred") | Screen Studio <https://screen.studio/guide/auto-zoom> |
| Zoom and pan "to draw attention to key actions"; callouts, arrows and one theme "for a consistent look, style, or brand across videos" | TechSmith Camtasia <https://www.techsmith.com/learn/tutorials/camtasia/animations/>, <https://www.techsmith.com/learn/tutorials/camtasia/annotations/> |
| Anticipation (the camera arrives before the ring draws) and staging (one emphasised thing per shot) | Twelve basic principles of animation <https://en.wikipedia.org/wiki/Twelve_basic_principles_of_animation> |
| Words on screen: two lines at most, at most 20 characters per second | Netflix timed-text style guide <https://partnerhelp.netflixstudios.com/hc/en-us/articles/217350977-English-Timed-Text-Style-Guide> |
| No flashing, readable contrast | WCAG 2.2 criteria 2.3.1 and 1.4.3 <https://www.w3.org/WAI/WCAG22/Understanding/three-flashes-or-below-threshold.html>, <https://www.w3.org/WAI/WCAG22/Understanding/contrast-minimum.html> |
| Kinetic type: few animated things at once, test muted (vendor blogs, low weight) | <https://hera.video/blog/kinetic-typography-video-generator-guide>, <https://www.nemovideo.com/blog/kinetic-typography-product-ads> |

**Tooling:** Remotion and Motion Canvas need a headless Chromium that is not installed here (hundreds of MB on a 6 GB disk), and Remotion's licence terms
for for-profit use could not be confirmed, so the same ideas run offline in `tools/engine.py` (Python + Pillow + ffmpeg, nothing downloaded): a frame is a pure function of time,
the camera interpolates a crop of the recording and the frame it sits in together, callout regions are in recording pixels so they follow the camera (and are
keyframed where the recorded chat scrolls).

## Decisions the owner must make before posting

1. **Listen once.** The three UI sounds and the mix levels have **not been heard by a person**: I measured (loudness, true peak, the real playback sits inside its window and is quiet in the 3 s before: `tools/verify.py`) but could not listen. The plain cuts have no voice, so there is no AI-voice or ElevenLabs question to settle before posting them.
2. **Narration.** The `-narrated` cuts are ready (status note at the top); listen to them once, and label the voice as AI-generated where the platform asks. The hook is not in the first person, so it does not speak for you.
3. **The "I built an audio editor you talk to." hook** (LinkedIn): it is the opening of the owner's own post 1; keep it only if that is true for how the owner wants to present the project.
4. **LinkedIn shape**: 1:1 was chosen. `launch-reddit.mp4` (16:9) also works on LinkedIn desktop. Say if you want a 4:5 or 16:9 LinkedIn file; the engine renders any of them from the same script.
5. **"Demo tracks are short synthetic loops"** is on screen in the Instagram end card only (the LinkedIn and Reddit cuts showed it on the limits slide, removed on 2026-10-24). It comes from the owner's own posts (now `marketing/social-kit/`); nothing in the app, the website or the docs states it. Confirm it is true.
6. **Reddit:** pick the community, re-read its rules the day you post (none could be read from here), check it allows video posts and self-promotion, and put the post text in the first comment (video posts have no body). Copy: `marketing/social-kit/reddit.md`.
7. **LinkedIn `.srt`:** the words are already burned in. Upload the `.srt` only for accessibility; LinkedIn then draws captions over the picture and the words appear twice.
8. **Instagram:** the safe zone uses Meta's ad numbers (no organic figure is published); check the in-app preview. The vertical-grid crop (3:4) was not confirmed from Instagram itself; the hook text sits inside it. Pick the cover frame at about 1.5 s.
9. **Agent name:** the recordings show no model name and the video says none. The existing posts say the agent in the recordings is Claude; keep that in the post text if you want it said.
10. **Music:** none is used. Adding trending audio on Instagram is your choice (it "can also impact distribution", but check the licence for a business account).
11. **Version and release:** the cuts name no version, on purpose, so they stay true after the next release. Do not add one (`marketing/README.md`, "Evergreen media rules").
12. **Sign-off wording:** the end cards say "Free, open source" and (LinkedIn) ask "Which prep job would you hand off first?". They say nothing about signing. Change any of it in `tools/launch.py` and re-render.

## Posting copy (existing, already checked against the same facts)

| Platform | File to post | Copy |
|---|---|---|
| LinkedIn | `out/launch-linkedin.mp4` | `marketing/social-kit/linkedin-posts.md`, **post 1** (launch); pin its comment. Swap the attachment from `reel-highlights.mp4` to this file |
| Reddit | `out/launch-reddit.mp4` | `marketing/social-kit/reddit.md`: **r/DJs** (post 1) or **r/opensource** (post 4); body as the first comment; do not post two on one day (`calendar.md`) |
| Instagram | `out/launch-instagram.mp4` | `marketing/social-kit/instagram.md`, **caption 1** (the lead reel) |

## ElevenLabs credits

- Characters sent for the earlier clips (the ones in `out/narration/`): **3,708** in 76 requests (7 lines on Instagram, 12 on LinkedIn, 11 on Reddit, two takes each, a few extra takes for tight lines, and re-written lines when a take ran too long). Voice only; no sound-effect generation (the sounds are synthesised in code so the un-narrated files stay free of ElevenLabs audio).
- Account counter from the API after the last request: **5,617 of 10,000 used** (free tier). The owner confirmed 8,091 remaining at hand-over (counter 1,909), so **4,383 remain**; the counter resets on 2026-11-09 (next reset time from the API).
- The key was read only from the environment inside the commands that used it and handed to curl on stdin; it is in no file, log or argument (searched the working folder for it before it was added to the repo: none; `narrate.py` reads `ELEVENLABS_API_KEY` from the environment and nothing else).

## Checks done

- Contact sheets of exact frames inspected frame by frame (`launch.py <key> still ...`, and again on the finished files). Fixes made from them: every crop stays above the recording's own caption card (y 684), callout regions re-measured on native frames with a 50 px grid and keyframed where the chat scrolls (the tool chip, the request bubble, the three chips), each shot cut inside the stretch where the chat holds still, the playhead ring follows the measured playhead (15.6 px/s), the ring is shortened on the square and tall cuts so its chip does not land on the title or the note, no two callouts overlap.
- Source times: each shot is asserted by `launch.py` to lie inside the burned-in caption it is cut from (caption starts re-detected with `marketing/reels/tools/detect_captions.py` and matching the reels' `spec.py`), a silent shot never overlaps the app's sound, and the Listen shot starts 0.25 s before the sound (92.4 s against the sound's 92.65 s) and ends inside it (101.6 s; the sound runs to 109.26 s). Windows re-checked with `silencedetect -55 dB, d=0.5`.
- Brand and contrast: `brand.py` fails the import under 4.5:1 for any of its text colours; `engine.py` also checks every title, list, note, diagram label, lockup and end-card line against the brightest pixel of the background behind it and refuses to build under 4.5:1 (the gradient's darker end counts for stressed words), and asserts that each of them lies inside its layout's safe area (the tall one: x 120-960, y 269-1248). The reels' pictures are byte-identical to before the shared drawing moved into `brand.py` (hash-compared: background, card background and the mark at 84 and 150 px).
- `tools/verify.py`: every file is H.264/AAC, 30 fps, correct frame size and duration, -13.9 to -14.0 LUFS and -1.2 to -1.5 dBTP (the first LinkedIn mix came out of the AAC encoder at -0.4 dBTP, so `audio.py` now measures the file and re-encodes under -1); the real app audio sits inside its window (-11 to -12 dB mean there, 25 dB or more quieter in the 3 s before).
- Content: every claim on screen is in the claim ledger (`script.md`) with its source on the new footage; none is a number or reading that a release can change.
- Re-cut on new footage, 2026-12-20 (and before that 2026-10-26): `launch.py <li|rd|ig> render` for the three pictures (1.5 to 3.5 min each), then `assemble.sh` (audio mix, `.srt`, contact sheets) and `verify.py`: every file is H.264/AAC at 30 fps, -13.9 to -14.0 LUFS and under -1.2 dBTP, and the app's own sound is inside its window and quiet in the 3 s before (mean -13.2 to -13.5 dB inside, under -43 dB before). The Python 3.13 on this machine has no `audioop`; the mix ran under Python 3.12.
- Not done: no listening test (of the plain or the narrated cuts), no test in the apps themselves (LinkedIn, Reddit and Instagram uploaders), no read of any subreddit's live rules.

## Unverified (from `research.md`, section E)

Reddit's own video limits and every subreddit's current rules; Reddiquette's wording; any first-party evidence that founder-voice framing helps on LinkedIn; Instagram's organic safe-zone numbers and its 3:4 grid crop; Product Hunt's video guidance; Remotion's licence terms (not used); that Instagram's Help Center and Reels page disagree on maximum length (they do).

## Re-render, re-narrate, re-mix (all offline)

Needs Python 3.12 or older (`audio.py` uses `audioop`, removed in 3.13) with Pillow and the system FriBiDi library (Pillow's wheels bundle raqm but load FriBiDi at run time, `libfribidi0` on Debian/Ubuntu; without it Pillow falls back to basic layout and Inter is not kerned), ffmpeg and ffprobe on the PATH, and the three demo recordings. The shared inputs are the `dj-beatmatched-transition.mp4`, `dj-extended-club-intro.mp4` and `dj-mini-mix.mp4` files in `website/public/demos/`; to use copies instead, put them under `marketing/launch-video/` and set `EDYTLAB_DEMO_DIR` to their directory. The look comes from `marketing/reels/tools/brand.py`, which reads the shared `website/app/globals.css` and `website/public/logo.svg` files. It uses Inter from Debian/Ubuntu's `fonts-inter` in `/usr/share/fonts/opentype/inter`; for the launch video, `EDYTLAB_REEL_FONT_DIR` may point to a copy under `marketing/launch-video/`. These website and system files are shared read-only inputs. The caption and sound windows come from `marketing/reels/tools/spec.py`. Run everything from `marketing/launch-video/tools/`. `work/` is created on demand and is git-ignored.

```
cd marketing/launch-video/tools
mkdir -p ../work/sfx && python3 -I sfx.py ../work/sfx   # the three synthesised UI sounds (assemble.sh does this when they are missing; sfx.py needs the folder to exist)
python3 -I launch.py <li|rd|ig> still 5 12 30        # contact sheet of exact frames -> ../work/qc_<key>.png
python3 -I launch.py <li|rd|ig> render out.mp4       # silent picture (about 5-15 min per cut on a shared machine)
python3 -I launch.py <li|rd|ig> cues ../work/cues_<key>.json
python3 -I audio.py mix ../work/cues_<key>.json out.mp4 final.mp4 [--no-sfx]
python3 -I mksrt.py ../work/cues_<key>.json final.srt
./assemble.sh                                        # rebuild the mp4s, .srt files and contact sheets in out/ (overwrites them; needs out/picture-only/); ./assemble.sh --help
# assemble.sh does not render the pictures: `launch.py <key> render` writes each one first. To change one or two cuts only, run its per-cut lines for those keys,
# and move the files they replace into marketing/archive/ (README there) before overwriting them.
python3 -I verify.py                                 # after assemble.sh: the index rows and the real-audio-window check
```

To re-cut after the demos are re-filmed again: `marketing/reels/tools/detect_captions.py` and `silencedetect` for the caption and sound windows (put them in the reels' `spec.py`), `tools/grid.py` (a gridded native frame of a demo, in source pixels) to place the regions in `launch.py`'s `REG` and each callout, `launch.py <key> still ...` to check, then `render`, `assemble.sh`, `verify.py`. `Plan.clip` refuses a shot outside its caption's window, a silent shot that would let the app's sound in, and a Listen shot that does not start on the sound.

### Re-narrating

The 2026-12-20 narration was generated through the ElevenLabs MCP connector (one `creative_generate_speech` call per line, Roger, `eleven_v4`), the files downloaded into `out/narration/`, each line's spoken length checked against the gap to the next caption, and mixed from `tools/` with `python3.12 -I audio.py mix ../work/cues_<key>.json ../out/picture-only/launch-<cut>-picture-only.mp4 ../out/launch-<cut>-narrated.mp4 --narration ../out/narration/narr_<key>.json` (`launch.py <key> cues` writes the cue file). With an API key instead, the older route below still works:

```
# the lines in ../out/narration/*/lines_*.json and script.md were written for the earlier takes: check them against the new footage, re-time them to
# `launch.py <key> cues` (its "scenes" give each section's start and end), and write the new lines_*.json first. gen skips takes whose .mp3 exists, so use a fresh folder:
#   set -a; . <env file>; set +a; python3 -I narrate.py gen ../out/narration/li/lines_li.json ../work/narr/li 2
#   python3 -I narrate.py pick ../out/narration/li/lines_li.json ../work/narr/li ../work/narr/narr_li.json
#   python3 -I audio.py mix ../work/cues_li.json ../out/picture-only/launch-linkedin-picture-only.mp4 final.mp4 --narration ../work/narr/narr_li.json
```

To use your own voice: record the lines, write `narr.json` as `[{"t": seconds, "file": "line.wav", "gain_db": 0}, ...]` and run `audio.py mix` on a `picture-only` file. The committed `narr_*.json` and `lines_*.json` carry the earlier cuts' times, so they are the format to copy, not a timing to reuse.
`narrate.py gen` also writes a word-timing `.json` per take next to each `.mp3`; `narrate.py pick` needs them. The committed `out/narration/` folders do not hold them (the committed `narr_*.json` already records the take chosen per line and its `speech_end`), so `pick` works on freshly generated takes, as above.
