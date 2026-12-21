# Video research, December 2026: motion, recording, tooling, narration, ideas, platform specs

Researched 2026-12-20 for the redo of every marketing video. The procedure that uses it is [`video-sop.md`](video-sop.md). This file builds on, and does not repeat, [`launch-video/research.md`](launch-video/research.md) (LinkedIn, Reddit and Instagram rules, launch-video structure, section M on easing, springs, callouts, reading speed, WCAG) and the Remotion licence reading in the v0.7.0 promo's README (that promo was retired from the tree on 2026-12-20; its files are in git history at `ab919dea`, the last commit that has them). Where a row here updates one there, it says so.

Status of each row:

- **read**: I opened the page today and the line is quoted from what it returned.
- **measured**: I ran a command on a file and the number is its output.
- **secondary**: a summary of a primary source I could not open, or a vendor or practitioner opinion. Low weight.
- **unverified**: not confirmed by anything I could open. Not relied on.

---

## 1. Where the current videos fall short (measured on the files in this repo)

| Finding | Evidence | Status |
|---|---|---|
| The three demo recordings are 1280x776 at **15 fps** | `ffprobe website/public/demos/*.mp4`: `h264,1280,776,15/1` for all three (193.7 s, 122.7 s, 155.0 s) | measured |
| They were filmed at a device scale of 1 on a 1440x900 display | `make-demo-videos.mjs`: `CROP = "1280:776:80:82"`; `suite.mjs` `screenSize()` falls back to `1440x900`; `record()` defaults `fps = 15` | read (code) |
| So every zoom is an upscale. The launch engine caps zoom at 2.15-2.3x for that reason | `launch-video/research.md` M: "Zoom is capped at 2.15-2.3x because the source is 1280x776" | read (repo) |
| The cursor is the X pointer burned into the frame: it cannot be restyled, smoothed, enlarged or hidden afterwards | `suite.mjs` passes no `-draw_mouse 0` to x11grab, whose default draws the pointer; `stories/human.mjs` moves the real X pointer so that "the recording shows the cursor, the hover and the press" | read (code) |
| The reels and the launch video are all cut from the same three DJ demos | `reels/README.md`, `launch-video/script.md` (footage table: BT, EI, MM only) | read (repo) |
| Two motion engines draw the same brand: Python + Pillow (`launch-video/tools/engine.py`, `reels/tools/render.py`) and Remotion (the v0.7.0 promo's `remotion/`, now `marketing/studio/`) | both READMEs | read (repo) |
| The v0.7.0 promo already filmed at a device scale of 2 (3200x2000 region) but at 15 fps | the v0.7.0 promo's README (in history at `ab919dea`): "The footage is 15 frames a second ... typing and the playhead are a little less smooth than a 30 fps capture would be"; `stories/promo.mjs` `stageWindow()` | read (repo) |
| No published cut has a voice or music; every narration clip in the repo is free-plan ElevenLabs audio and is archived | `reels/README.md`, `launch-video/README.md`, `archive/README.md` licence notes | read (repo) |
| Nothing films the MCP server, a terminal, Claude Desktop or Claude Code, ALAC import, the history graph (outside the v0.7.0 promo, which names its version and is off the site), transcription or stems | `stories/demos.mjs` holds three DJ journeys; `docs/agents/website.md` "Videos" | read (repo) |
| The site plays every video on request, never on its own: a poster that is a link, swapped for a `<video controls autoPlay>` only when pressed | `website/components/landing/featured-video.tsx` header comment | read (code) |

**Gaps in the earlier research that this file fills:** no measurement of a reference launch video (section 2), nothing on cursor re-drawing or capture DPR (section 3), Remotion rejected for lack of Chromium and an unread licence while the repo has since rendered with both (section 4), nothing on paid-plan ElevenLabs, music licences or speaking rate (section 5), no ideas beyond the DJ demos (section 6), and no TikTok, YouTube Shorts, X, Product Hunt or website rows (section 7).

---

## 2. Motion design for software product videos

### 2a. A reference measured, not described: Linear's changelog videos

The changelog page `https://linear.app/changelog` embeds its feature videos as plain `<video preload="metadata" ... poster=...>` elements (read from the page's HTML, 3 videos on 2026-12-20). I downloaded the three MP4s and measured them:

| File (Linear CDN id) | Frame | fps | Length | Loudness (ebur128) | Hard cuts (`select='gt(scene,0.25)'`) | What it shows (contact sheet, 12 frames) |
|---|---|---|---|---|---|---|
| `9e1278d8…` | 1920x1080 | **60** | 29.7 s | -21.9 LUFS | **0** | One feature ("GitHub loop triggers"): a chat composer types the request, the message posts, three result cards scroll in, then a title card "GitHub loop triggers", "Now available", the logo. Dark UI, staged data (made-up names and issue ids), no cursor visible, no 3D tilt |
| `80f59b06…` | 1920x1080 | **60** | 28.5 s | -18.7 LUFS | **0** | Abstract motion graphic of the same feature: words on a dial, shallow depth of field (out-of-focus text in front and behind), a camera that orbits; ends on a one-line claim and the logo |
| `3922f252…` | 1920x1440 | 30 | 17.2 s | not measured | not measured | 4:3 loop |

Status: **measured** (the files) and **read** (the HTML). What it supports: one feature per video, 17-30 s, a 60 fps master, continuous camera moves with no hard cut inside the feature, staged realistic data, a short title card and the logo at the end, quiet audio. What it does not support: anything about reach or performance; Linear publishes no numbers.

### 2b. Verified technique (primary design-system and tool docs)

| Technique | Source | Quoted line | Status |
|---|---|---|---|
| Motion must earn its place | Apple HIG, Motion, <https://developer.apple.com/design/human-interface-guidelines/motion> | "Add motion purposefully, supporting the experience without overshadowing it. Don't add motion for the sake of adding motion." | read |
| Feedback motion short and exact | same | "Aim for brevity and precision in feedback animations." | read |
| Do not rotate the world; no slow wobble | same (visionOS section, the general human-factors reason) | "In general, avoid letting people rotate a virtual world."; "avoid showing an oscillation that has a frequency of around 0.2 Hz because people can be very sensitive to this frequency" | read (stated for visionOS; applied here as a limit on 3D tilt and on the 0.9 Hz callout pulse, which is well away from 0.2 Hz) |
| Frame rate | same | "maintaining a consistent frame rate of 30 to 60 fps typically results in a smooth, visually appealing experience" | read (stated for games) |
| Only animate to show cause and effect | Vercel Web Interface Guidelines, <https://vercel.com/design/guidelines> | "Only animate when it clarifies cause & effect or when it adds deliberate delight" | read |
| Animate transform and opacity, nothing else | same | "Explicitly list only the properties you intend to animate (typically `opacity`, `transform`)." | read |
| Video, not GIF, with a still and reduced motion | same | "Prefer `<video autoplay muted loop playsinline>` for looping animation. ... Provide a still alternative & honor `prefers-reduced-motion`." | read |
| Scale a wrapper, not text | same | "Scaling text can change smoothing. Prefer animating a wrapper instead of the text node." | read (in Remotion this means: put kinetic text in a scaled container, render text at final size) |
| Easing and duration tokens are now legacy; springs replace them | Material 3, Easing and duration, <https://m3.material.io/styles/motion/easing-and-duration/tokens-specs> | "In the expressive update, components and motion now use the motion physics system, which uses springs. ... The easing and duration system is still used for transitions ... but is no longer maintained." | read (updates `launch-video/research.md` M, which cited the Material Components Android curves as current) |
| Durations by distance | same | short 50-200 ms, medium 250-400 ms, long 450-600 ms ("often paired with emphasized easing ... for large expressive transitions"), extra-long 700-1000 ms ("usually used for ambient transitions") | read |
| Auto-zoom on clicks; the cursor is re-drawn from recorded movement | Screen Studio, <https://screen.studio> | "It records your screen, ignoring the mouse cursor, and then adds the cursor back in the final video. This is possible because Screen Studio records precise mouse movement data and synchronizes it with the recorded video."; "Screen Studio looks at what you did while recording, like where you clicked, and zooms in on the moments that matter." | read |
| Cursor treatment | same | "Change the cursor's size and style after you record"; "Hides when idle. When the cursor rests, it steps out of view until you move it again."; "Loop cursor position ... for videos that loop seamlessly" | read |
| Motion blur on fast moves; 60 fps export | same | "Optics-based motion blur makes every quick move look far smoother, the way a camera would film it."; "MP4 in 720p, 1080p, or 4K at up to 60 fps" | read |
| Re-aim on aspect change | same | "Change the aspect ratio of your video with one click. Zooms, layouts, and captions adjust automatically." | read (our layouts already do this per cut) |
| Camera motion blur in code | Remotion, `<CameraMotionBlur>`, <https://www.remotion.dev/docs/motion-blur/camera-motion-blur> | "produces natural looking motion blur similar to what would be produced by a film camera"; shutter angle "common values ... 30 fps / 180° or 90° ... 60 fps / 180° or 90°"; samples "Recommended values: 5-10."; "The technique is destructive to colors." | read |
| 3D in Remotion renders headless | Remotion, `@remotion/three`, <https://www.remotion.dev/docs/three> | "Three.JS does not render with the default OpenGL renderer - we recommend to set it to `angle`." | read |

### 2c. Vendor and practitioner opinion (low weight, not relied on alone)

| Claim | Source | Status |
|---|---|---|
| "Kinetic UI, not a screen recording": rebuild only the relevant UI so a step takes seconds, but keep it true to the product ("If potential customers find that the software isn't what they expected ... they may be let down.") | Zelios agency, <https://zelios.agency/saas-animation/> | secondary (agency blog) |
| One job per animation in SaaS motion graphics | LinkedIn article, <https://www.linkedin.com/pulse/saas-motion-graphics-give-animation-one-job-harshalkumar-patil-auddf> | secondary (search snippet only) |
| Screen Studio defaults look "just okay" and need hand polish | LinkedIn post, <https://www.linkedin.com/posts/ian-mcclanan-a01815a0_screenstudios-default-settings-make-product-activity-7398588494245396481-ydaB> | secondary (snippet; content not opened) |
| Users ask for "Zoom range", "Follow delay & speed" controls on auto-zoom because the default "is a little bit too aggressive with how much it follows the mouse" | Screen Studio feature request, <https://hub.screen.studio/p/advanced-auto-zoom-adjustments> | read (a user's request, not Screen Studio's guidance) |

Not verified: anything about Arc, Raycast, Vercel or Figma launch videos specifically. I could not watch them, and no primary page describes their technique; the Linear rows above are the only measured reference.

### 2d. The motion kit v2 (what the SOP enforces), derived from the rows above

1. **One feature, one video, 15-45 s for social.** Hook on screen by 0.5 s, the product by 3 s (Instagram "first 3 seconds", in `launch-video/research.md` C).
2. **No hard cut inside a feature.** The camera moves continuously between the request, the tool chips and the waveform (Linear: 0 scene cuts in 29.7 s). Cuts only between features, as a 0.3-0.5 s dissolve or a match move.
3. **Springs for everything that settles** (Material 3 now uses springs): Remotion `spring()` with damping high enough for under 3 % overshoot on UI chips and the camera, never a bouncy default. Easing curves only for fades.
4. **Camera:** zoom only to where the action is (the composer when typing, the chip when the tool runs, the waveform when it plays); at most two zoom levels per shot; never past 1 output pixel per source pixel (section 3 makes that 2.4-2.8x possible). Motion blur (`<CameraMotionBlur shutterAngle={180} samples={6}>`) only during camera moves, checked on stills for colour damage.
5. **Cursor re-drawn, not filmed** (section 3): a high-resolution pointer about 1.5x the system size, path smoothed with a critically damped spring, a soft click ripple, hidden after 1 s at rest.
6. **3D tilt and depth: hook and end card only.** A perspective tilt of at most 8° around one axis, eased in and held, with a soft shadow under the app card. Never a continuous rotation (Apple: do not rotate the world) and never an oscillation near 0.2 Hz. This is taste, not a verified finding; drop it if a still looks gimmicky.
7. **Kinetic type:** unchanged from `launch-video/research.md` M (word reveal, two lines at most, 20 characters per second at most), text rendered at final size inside a scaled wrapper (Vercel).
8. **Master at 60 fps when the footage is 30 fps or better;** 30 fps otherwise. A 15 fps capture shown at 60 fps only repeats frames.
9. **Sound design:** the app's own playback is the hero sound; synthesised UI ticks and whooshes (`launch-video/tools/sfx.py`) at low level; no stock music by default (section 5).

---

## 3. Screen-recording technique and what `apps/desktop/e2e-native` could add

| Topic | Today | Recommendation | Basis |
|---|---|---|---|
| Device scale | Demos: scale 1, 1280x776 page. Promo: scale 2, 1600x1000 CSS page = 3200x2000 | **Scale 2 for every new recording** (`GDK_SCALE=2`, `stageWindow()` from `stories/promo.mjs`), page 1280x776 or 1600x1000 CSS. A 1080-wide 9:16 card showing the whole 2560-px page can then zoom about 2.4x before it upsamples | measured above; arithmetic |
| Frame rate | 15 fps (`record()` default) | **30 fps** (`ctx.record({ region, fps: 30 })`), 60 fps where the ffmpeg log beside the file shows under 1 % duplicated or dropped frames on this 4-core machine. Never 15 fps for new footage | Apple HIG 30-60 fps (read); promo README limit (read) |
| Encode | `-preset veryfast -crf 20/28` | `-preset ultrafast -crf 16-18` during capture (the promo used `crf: 18, preset: "ultrafast"`), re-encode in the edit | promo.mjs (read) |
| Cursor | X pointer burned in | **`-draw_mouse 0`** on x11grab and log the pointer: `human.mjs` already knows every target point before it moves (`pointAt`, `press`); write `{t, x, y, down}` samples to `results.json` next to `captions` and `paces`, so the edit draws a smooth, larger cursor and click ripples (Screen Studio's method, read) | needs a small change in `suite.mjs` and `human.mjs` |
| Chrome | openbox decorations cropped by `CROP`; version masked by `MASK` | Keep region capture of the page only (promo's `region`), keep the `MASK` check on every take; the status bar's version is still on film | `make-demo-videos.mjs` (read) |
| Window size | fixed by the story | One page size per series (record all new stories at the same CSS size so camera boxes are reusable) | promo `shots.ts` uses CSS pixels (read) |
| Data | fixtures write synthetic tracks into `/home/dj/Music` | Keep synthetic, realistic names (Linear stages its data too, measured); never real artists' names or tracks; a speech fixture is needed for podcast ideas (section 6) | `fixtures.mjs`; evergreen rules |
| Model | real Claude through `claude-proxy.mjs` with `BUDGET_USD` | Unchanged; never `fake-llm.mjs` for footage captioned as Claude | `marketing/README.md` |
| Waits | `ctx.pace(3.5)` while the model works, 1.75 typing, 1.25 hands, 1 listening | Keep pace marks for the demos. In edits, show waits over 6 s as a speed ramp with a visible "N× speed" badge (the promo's practice) or cut them with a dissolve; never speed up a stretch with audible app sound | promo README (read) |
| Audio | Pulse null sink `demo.monitor`, skew 0.65 s fixed in `make-demo-videos.mjs` | Unchanged; re-measure the skew after any recorder change | `make-demo-videos.mjs` comment (read) |
| Terminal footage (MCP idea) | none | A story that opens `xterm` (or `alacritty`) at a fixed font size under the same Xvfb, types `claude mcp add ...` and runs Claude Code against `edytlab-mcp`, recorded with the same `record()`; or render the terminal from a transcript in the edit (kinetic UI), labelled as a re-creation | not built |

---

## 4. Tooling: what renders the edit

| Option | Licence (read today) | Runs here offline, no GPU? | Fit |
|---|---|---|---|
| **Improve `launch-video/tools/engine.py`** (Python, Pillow, ffmpeg) | ours (MIT) | yes (it is how the current cuts were made) | Proven, but every effect is hand-written: no text layout engine beyond Pillow, no motion blur, no 3D, slow per-frame Python, a second copy of the brand next to the Remotion one |
| **Remotion** 4.x (React, renders in headless Chromium) | "You are eligible to use Remotion for free if you are: an individual, whether for personal or commercial use; an organization or team of individuals with up to 3 people ..."; "Under the Free License, you can automate any number of renders locally or in the cloud." (<https://www.remotion.dev/docs/license/faq>, read). Source-available, not open source; versions pinned in this repo | **yes, measured today**: the v0.7.0 promo's `remotion/` (in history at `ab919dea`; `marketing/studio/` since), `pnpm install --ignore-workspace` (19.8 s), then `node scripts/stills.ts R2 work/stills 3 8` with `REMOTION_BROWSER_EXECUTABLE=/opt/pw-browsers/chromium_headless_shell-1243/chrome-headless-shell-linux64/chrome-headless-shell` rendered both stills correctly in 23.9 s including the bundle. The promo rendered all five cuts here in October (about 0.5 s a frame on 4 cores, its README) | Already holds this repo's camera, safe-zone check in the browser (`SafeCheck.tsx`), tokens from `globals.css`, `.srt` export and audio mastering. Adds `<CameraMotionBlur>`, `spring()`, `@remotion/three` for depth, real CSS text layout |
| Motion Canvas | MIT (GitHub API: `motion-canvas/motion-canvas`, license MIT, last push 2026-07-02) | rendering is driven from its editor in a browser; a scripted headless render was not confirmed | unverified for unattended renders; no footage of ours in it |
| Revideo (Motion Canvas fork for headless rendering) | MIT (GitHub API: repo now `midrender/revideo`, last push 2026-07-15, 63 open issues and PRs) | designed for it, not tried here | Smaller project, moved owner, slower activity than Remotion (Remotion: last push 2026-12-20) |
| ffmpeg filters alone (`zoompan`, `perspective`, `xfade`, `minterpolate`, `drawtext`) | LGPL/GPL build already installed | yes (all present: `ffmpeg -filters`) | Glue only: fine for crops, crossfades and the demo captions; no layout, no springs, poor kinetic type. `minterpolate` cannot invent clean UI frames from a 15 fps source (unverified on our footage; do not use it to fake 60 fps) |
| Blender headless | GPL | not installed; EEVEE needs OpenGL, Cycles on CPU is slow | unverified; out of proportion for UI videos |

**Recommendation: Remotion, as one shared studio project.** It is the only option that already renders this repo's footage with the brand, safe-zone checks and audio pipeline on this machine (measured today with the preinstalled Chromium), and it adds motion blur, springs, real text layout and 3D that the Python engine would need hand-written. Make a new standalone project, `marketing/studio/` (outside the pnpm workspace, like `website/`), seeded from the v0.7.0 promo's `remotion/src` (camera, layout, brand, components) with the release-specific cuts removed; keep the Python tools for what they do well (`launch-video/tools/audio.py` mastering, `sfx.py`, `verify.py`, `reels/tools/detect_captions.py`, `sheet.py`) and freeze `engine.py` and `reels/tools/render.py` for rebuilding the archived cuts only.

Conditions: the owner confirms the Free License still applies (an individual, or a team of three or fewer); versions stay pinned and the licence is re-read before any upgrade (the promo README records "In Remotion 5.0, the license will slightly change"); `remotion.config.ts`'s fallback browser path (`chromium_headless_shell-1194/chrome-linux/headless_shell`) is stale on this machine and must read `REMOTION_BROWSER_EXECUTABLE` or the 1243 path above.

---

## 5. Narration, music and loudness

### 5a. ElevenLabs on the Starter plan (read today)

| Fact | Source | Quoted line | Status |
|---|---|---|---|
| Starter: $6 a month, 30,000 credits; text to speech costs 1 credit per character | ElevenLabs pricing FAQ (structured data from <https://elevenlabs.io/pricing>) | "Starter is $6 per month with 30,000 credits"; "Text to Speech uses 1 credit per character." | read |
| Starter carries a commercial licence and music commercial use | <https://elevenlabs.io/pricing> (Starter column) | "Commercial License"; "Music commercial use" | read |
| Paid-plan output is commercial and permanent; beta services excluded | <https://elevenlabs.io/docs/help-center/legal/can-i-publish-the-content-i-generate-on-the-platform> | "All paid plans include a commercial license, provided you're not using Beta Services."; "Content generated during a paid subscription can be used commercially, and indefinitely"; "Content created outside of a paid subscription (before or after) cannot be used commercially" | read. So the archived free-plan clips stay unusable even after upgrading: regenerate |
| Starter audio quality | pricing comparison table | Starter "128 kbps, 44.1kHz"; WAV/PCM 44.1 kHz only on higher plans | read |
| Credits roll over | pricing FAQ | "On paid plans, unused credits roll over for up to two months, up to 2x your quota" | read |
| Free regenerations on the website, not the API | pricing FAQ | "you're able to get 2 free regenerations within 2 hours if the text, voice, and model stay the same. This does not apply to ElevenAPI" | read |
| Speed control | <https://elevenlabs.io/docs/best-practices/prompting#pace> | "Values below 1.0 will slow the voice down, to a minimum of 0.7. Values above 1.0 will speed up the voice, to a maximum of 1.2. Extreme values may affect the quality" | read |
| Pauses: no SSML breaks on the newest models | same, Pauses | "Eleven v4 and Eleven v3 do not support SSML break tags." | read (write pauses as punctuation, a dash or a new sentence) |
| Delivery tags | same, Audio tags | "Writing tags that clearly describe the voice quality you want (e.g. `[low, gravelly voice]` rather than something that could be read as a sound cue) helps"; "a tag can occasionally be interpreted as a request for a sound effect" | read (for product narration use no tags or one calm-delivery tag; test) |
| Current models | ElevenLabs models list (<https://elevenlabs.io/docs/overview/models>) | `eleven_v4` "Our most emotionally rich, expressive speech synthesis model", character limit 100,000; `eleven_multilingual_v2` current; `music_v2_5` current, `music_v1` deprecated | read. The model is chosen per take and recorded in the take's notes, never in the media |

**Script length.** About 150 words per minute is the US conversational average (National Center for Voice and Speech, cited by <https://www.voices.com/tools/words_to_time_conversion>: "the average rate of conversational talk in the US is around 150 words per minute"; secondary). The reels' tools already budget `max_words = floor(max_seconds x 2.4)`, 144 wpm, with 0.3 s of air. Keep that: **at most 2.4 words per second of voice window, 2.2 for a calm read**, and roughly 6 characters per word, so a 60 s cut with voice over half of it is about 70 words, 420 characters per take. Three takes of each of 15 videos is about 19,000 characters, inside one month of Starter.

**Voice direction (for the brief):** one voice for the whole series; calm, close, mid-low, conversational, no announcer energy; plain claims, no superlatives; stress the verb of the request ("*describe* it"); say "edytlab" as "edit lab" (check the first take; fix with an alias or IPA, which the prompting guide supports on v4). A first-person line ("I built ...") in a synthetic voice is the owner's call and is disclosed in the post, or the owner records it.

### 5b. Music beds

| Source | What it allows | Risk | Status |
|---|---|---|---|
| **Synthesised in code** (extend `launch-video/tools/sfx.py`) or **the app's own fixture music** (`apps/desktop/e2e-native/fixtures.mjs` writes the synthetic demo tracks) | ours, MIT | none; also on-message (the product's own audio) | read (repo) |
| Eleven Music on Starter | Music Terms, Exhibit A (<https://elevenlabs.io/music-terms>, updated 09 October 2026): Starter "For Individual Use Only"; generation 17 min and download 30 min a month; "Music Streaming Distribution: Prohibited"; media rights "All online and offline commercial use permitted, except film, TV, radio, and Studio Games"; "No Attribution Required". Section 4.4 says streaming distribution includes distributing Output "on any streaming platform, digital service provider, or content-hosting service" | Whether a social video with a bed counts as "Music Streaming Distribution" is not settled by the text; owner decision before use | read |
| Pixabay music, YouTube Audio Library | royalty-free, but Content ID claims are reported on YouTube even for licensed tracks | claims on upload; licence differs per track | secondary (<https://www.facebook.com/fb-answers/can-we-use-pixabay-music-on-youtube/>, <https://audiodrome.net/for-creators/how-to-use-music-on-youtube-legally/>) |
| Platform trending audio (Instagram, TikTok) | added in the app at posting time | "Using trending audio can also impact distribution." (Instagram FAQ, in `launch-video/research.md` C); business-account licensing differs | read (earlier); owner's call |

**Default: no third-party music.** A bed, when wanted, is synthesised or cut from the fixture tracks, ducked at least 12 dB under any voice (common practice, unverified as a standard).

### 5c. Loudness

| Target | Source | Status |
|---|---|---|
| Keep **-14 LUFS integrated, true peak at most -1 dBTP, measured on the final AAC** for every social cut (the repo's existing practice: `launch-video/tools/audio.py` and the v0.7.0 promo's `remotion/tools/audio.py` (in history at `ab919dea`) re-encode until the file itself passes) | repo | read |
| AES TD1008 (2021) recommends programme-dependent targets for streaming, with speech quieter than music (summary: news/talk -18, mixed -17, pop music -16 LUFS) and -1 dBTP | Production Expert summary, <https://www.production-expert.com/production-expert-1/aes-update-loudness-recommendations-for-audio-only-streaming>; the AES document <https://www.aes.org/technical/documentDownloads.cfm?docID=729> was not opened | secondary |
| YouTube shows a "content loudness" figure relative to its reference level in Stats for Nerds and turns louder uploads down; it publishes no target | <https://productionadvice.co.uk/stats-for-nerds/> | secondary |
| Linear's changelog videos sit at -21.9 and -18.7 LUFS | section 2a | measured |
| Instagram, TikTok, LinkedIn, X and Reddit publish no loudness target | none found | unverified |

A narrated cut is still mastered to -14 LUFS; check that the voice is intelligible on a phone speaker (owner's listening pass).

---

## 6. Video ideas (evergreen: no version, count, model name or analysis reading)

Each idea names the footage it needs: **have** (in `website/public/demos/` today, but 15 fps at scale 1: re-record before reuse), **story** (a new `e2e-native` story with the real model), **owner** (needs the owner on camera, in voice or a decision).

| # | Idea and format | Platform, length, frame | Hook line (on screen in frame 1) | Footage |
|---|---|---|---|---|
| 1 | **One prompt, one transition.** The beatmatch-and-blend demo as a single continuous take: type, chips, the waveforms move, hear it | Reels, Shorts, TikTok; 20-30 s; 9:16 | "One sentence. One DJ transition." | have → re-record `8-demo-beatmatched-transition` at scale 2, 30 fps |
| 2 | **Edit audio from Claude Code or Claude Desktop.** Terminal: add the MCP server, ask for an edit, the project changes, open it in the app | X, LinkedIn, Reddit (r/ClaudeAI, r/LocalLLaMA per their rules); 45-60 s; 16:9 and 1:1 | "Your coding agent can edit audio now." (say only once a release carries `edytlab-mcp`) | story (terminal + app); waits for the release that ships the binary |
| 3 | **Tools, not vibes.** Zoom into the tool chips: every change is a named, deterministic tool you can read and undo | LinkedIn, X, site; 15-20 s loop; 1:1 and 16:9 | "The AI doesn't touch your audio. Tools do." | have (chips in every demo) → re-record |
| 4 | **Your first edit in a minute.** Open a file, type a request, listen, export | YouTube (searchable), Shorts cut; 60-90 s 16:9 + 30 s 9:16 | "From file to finished edit in plain English." | story (starts after onboarding so no key is on film) |
| 5 | **Remove the ums.** A spoken-word track: download the speech model in Settings (shown, it is the honest step), transcribe, remove fillers, play before and after | LinkedIn, Shorts, Reels; 30-40 s; 9:16 and 1:1 | "Cut the filler words. Keep the voice." | story + a speech fixture (synthetic voice made on the paid plan, or the owner's own recording) |
| 6 | **Try three versions, keep one.** The history graph: fork, compare, revert | LinkedIn, X; 25 s; 1:1 | "Undo is a tree, not a line." | story (graph view) |
| 7 | **By hand vs. by request.** Split screen: the same fade and gain done with the app's own manual controls, then as one sentence; real time on both sides | LinkedIn, Reels; 30-45 s; 4:5 or 9:16 | "Same edit. Two ways." | story (two takes of one task); no other product's UI on film |
| 8 | **Same edit, every file in a folder.** Export a chain, `batch_apply` over a folder, the file manager shows the results | LinkedIn, Reddit (r/podcasting if allowed); 30 s; 1:1 | "Do it once. Apply it to the folder." | story (folder of fixture files) |
| 9 | **Apple Lossless just opens.** Drag an ALAC `.m4a` in on Linux, it plays; a Linear-style "now available" loop | X, site changelog, LinkedIn; 12-15 s; 16:9 | "Apple Lossless files open everywhere." (on Linux by drag-and-drop or name, not the picker: say only what is shown) | story (an ALAC fixture, drag-and-drop) |
| 10 | **Split into stems, on your computer.** Download the stem model (shown), split a fixture track into vocals, drums, bass and other, solo each | Reels, Shorts, TikTok; 25-30 s; 9:16 | "Vocals, drums, bass, other. Locally." (never "isolate", never quality claims) | story |
| 11 | **Where your audio goes.** A motion-graphic diagram over the app: audio stays on the computer, only the chat goes to the provider you choose | LinkedIn, site privacy page; 30 s; 16:9 and 1:1 | "Your audio files never leave your computer." | kinetic diagram + have |
| 12 | **Prompt of the week** (series). One request, one result, same template each time | Shorts, Reels, TikTok; 12-20 s; 9:16 | the request itself | story per episode, one template in the studio |
| 13 | **Why I built it** (founder) | LinkedIn; 60-90 s; 4:5 | owner's own words | owner (camera or own voice) + have |
| 14 | **Product Hunt gallery video** | Product Hunt via a public YouTube link; 45-60 s; 16:9 | "Describe the edit. edytlab does it." | cut of 1, 3, 4 |
| 15 | **Website hero loop** | site; 8-12 s silent loop, 16:9, poster first, play on request (current site rule) | none (the poster carries the page's headline) | cut of 1 or 3 at 60 fps |

**Top five to make first:** 1 (strongest hook, footage path exists), 3 (the product's core difference in 15 s, reusable everywhere), 4 (searchable, evergreen, feeds Shorts), 2 (new audience; schedule with the release that ships `edytlab-mcp`), 5 (first idea outside DJing, opens podcasters and video editors).

---

## 7. Platform specs, December 2026

Updates `launch-video/research.md` A-C where it differs. "Ads" means the platform stated it for ads; organic limits are often looser.

| Platform | Frame | Length | Safe zone | Captions | Source and status |
|---|---|---|---|---|---|
| **LinkedIn** | 1:1, 4:5, 9:16, 16:9 (ads); organic "Aspect ratio: 1:2.4 - 2.4:1" | organic "Maximum video duration: 15 minutes", 5 GB | none published | burn in (muted viewing); SRT upload adds a second copy | `launch-video/research.md` A (read 2026-10-10; not re-read) |
| **Reddit** | 16:9 or 1:1 safest (unverified) | Reddit Ads help: "Maximum file size 1 GB Maximum frame rate 30. Length 2 seconds to 15 minutes Recommended: 5–30 seconds."; video in comments "max length of 3 minutes" | none published | burn in | secondary (ads help snippet via search; <https://support.reddithelp.com/hc/en-us/articles/48109333836692-How-do-I-add-video-in-comments> snippet); organic post limits **unverified**; each subreddit's rules must be read the day of posting |
| **Instagram Reels** | 9:16, 1080x1920 | "Reels can be anywhere from 3 seconds to 3 minutes long." (<https://about.instagram.com/blog/tips-and-tricks/how-to-make-instagram-reels>); "Reels over 3 minutes won't be recommended to new audiences." (<https://about.instagram.com/features/reels>) | Meta ads: 14 % top, 35 % bottom, 6 % sides (earlier research); the profile grid shows a 3:4 crop (Buffer, <https://buffer.com/resources/instagram-image-size/>) | burn in | read (length, snippet of Instagram's own pages); grid crop secondary; organic safe zone unverified |
| **YouTube Shorts** | square or vertical | "Any videos uploaded on or after this date with a square or vertical aspect ratio up to three minutes in length will be categorized as Shorts" (<https://support.google.com/youtube/answer/15424877>) | none published for organic | burn in; YouTube auto-captions also exist | read |
| **TikTok** | 9:16 ≥ 540x960 recommended (ads) | auction in-feed ads "up to 10 minutes" (<https://ads.tiktok.com/resources/help/article/tiktok-auction-in-feed-ads>) | TikTok's page shows safe-zone images without numbers; third parties give 240 px top, 660 px bottom, 120 px sides on 1080x1920 (<https://www.bannersquad.com/tiktok-ad-specs/>) | burn in | read (ads snippet); safe-zone numbers secondary; organic length unverified |
| **X** | "Aspect ratios: 1:2.39 - 2.39:1 range (inclusive)"; "Maximum resolution: 1920 x 1200 (and 1200 x 1900)" | "If you aren't subscribed to X Premium ... you can still upload videos up to 140 seconds long with a maximum file size of 512MB."; "All videos posted to X that are 60 seconds or shorter will automatically loop." | none published | burn in | read (<https://help.x.com/en/using-x/x-videos>) |
| **Product Hunt** | 16:9 on YouTube | 30-60 s by convention (unverified) | n/a | n/a | YouTube links only, full URL, public or embeddable: secondary (<https://www.clevera.ai/blog/product-hunt-launch-video>; Product Hunt's own <https://help.producthunt.com/en/articles/11869741-youtube-link-troubleshooting> snippet: "Ensure that your video settings allow public sharing or embedding") |
| **Website** (`/videos/<slug>`, home, DJ page) | any; 16:9 videos carry WebVTT | short; the hero loop 8-12 s | n/a | `.vtt` from the `.srt` (`lib/srt-to-vtt.ts`) | repo rules: copies byte-identical to `marketing/` (`lib/videos.test.ts`), poster first, play on request (`featured-video.tsx`), one video per watch page; Vercel guideline: a still alternative and `prefers-reduced-motion` for any loop (read) |

---

## 8. What I could not verify

- How Arc, Raycast, Vercel, Figma or Apple launch videos are made (could not watch them; no primary description). Only Linear's three changelog files were measured.
- Whether Motion Canvas renders unattended without its editor; Revideo was not tried here.
- Whether `minterpolate` gives usable 60 fps from our 15 fps UI footage (assumed not; not to be used to fake frame rate).
- Organic upload limits for Reddit and TikTok, organic safe zones for Instagram, TikTok and Shorts, Instagram's 3:4 grid from Instagram itself, Product Hunt's help text on video (its help pages were only seen as snippets).
- Loudness targets for Instagram, TikTok, LinkedIn, X and Reddit; the AES TD1008 text itself.
- Whether Eleven Music on Starter may be used under a social video ("Music Streaming Distribution: Prohibited" vs "All online and offline commercial use permitted"): owner decision, made 2026-12-21: organic posts only, not paid ads (`assets/MANIFEST.md`, decision 3).
- Whether YouTube or Meta require an AI-content label for a synthetic narration voice on a product video.
- That the x11grab capture holds 30 or 60 fps at scale 2 on this 4-core machine (to be measured on the first new take from the ffmpeg log).
- Legal reading of the Remotion Free License for this project beyond the published text (the owner confirms eligibility).
