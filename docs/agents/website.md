# Website

Read before touching anything under `website/`, a demo or a video.

## The app

- Separate Next.js 16 app, deliberately **outside** the pnpm workspace (so Vercel builds it standalone), with its own lockfile. The package is `edytlab-website`, so `pnpm --filter` does not reach it: `cd website && pnpm install --ignore-workspace`, then `pnpm test`, `pnpm typecheck`, `pnpm lint` (`eslint .`) and `pnpm build`.
- Animation is GSAP (`gsap`, `@gsap/react`). Components that animate need the `"use client"` directive, must respect `prefers-reduced-motion`, and must render their content visible without JavaScript.
- Vercel deploys only `main` and branches with `website` in their name (`website/vercel.json` → `git.deploymentEnabled`, pinned by `lib/vercelConfig.test.ts`).
- The Hobby plan allows 100 deployments a day and counts every one Vercel creates, including those the `ignoreCommand` cancels, so app-only branches must not create any. Put `website` in the name of a branch that changes `website/` to get a preview.
- CI's `website (test)` job tests, type-checks, lints and builds the site (#1209), so a build-only error fails the PR rather than the production deploy.
- `crates/tools/tests/website_tool_docs.rs` checks tool names and counts in the site copy, so a tool rename or a new tool needs the site updated in the same PR.

## Site pages

- A new site page: `website/app/sitemap.ts`, plus `lib/seo.test.ts` and `lib/marketing-pages.test.ts`.
- A site page's content changes (or a page is added): set or bump its date in `PAGE_UPDATED` (`website/lib/seo-core.ts`), taken from `git log -1 --format=%cs -- <the page's source files>`. It is the sitemap's `lastmod` and the `dateModified` of the page's `Article` data. Move it for a change to what the page says, never to look fresh; `SITE_UPDATED` is only the fallback, and `seo.test.ts` fails when a page has no date of its own.

## Videos

### Making a video, and what the site serves

- Making or redoing any marketing video (brief, claim ledger, recording at scale 2 and 30 fps or more, the Remotion edit, ElevenLabs narration, mix, measurable QC, publish, archive): follow `marketing/video-sop.md`; its research and the ideas list are in `marketing/video-research-2026.md`.
- Demo videos: `website/lib/demos.ts` lists them, the files live in `website/public/demos/` (`<slug>.mp4` + `<slug>.jpg`), and `lib/demos.test.ts` fails if the list and the folder drift.
- Launch video and reels (`/videos`): `website/lib/videos.ts` lists them, and the files in `website/public/videos/` (`<slug>.mp4` + `<slug>.jpg`, plus `<slug>.vtt` for a 16:9 video's captions) are **copies** of the plain cuts under `marketing/` (the launch video and the reels; never a `*-narrated*` file, `audio/`, `sfx/`, `archive/` or the 1:1 cut: the site plays the plain cuts with no synthetic voice, the archive's narration is ElevenLabs free-plan audio, and the 1:1 cut repeats another).
- `lib/videos.test.ts` fails if a copy is not byte-identical (SHA-256) to its source, if the list and the folder drift, or if a `seconds`, `width` or `height` is not the file's own header; a re-cut in `marketing/` has to be copied over, its `.srt` converted (`lib/srt-to-vtt.ts`), its poster retaken (`posterAt`) and its `moments` (what happens, in order) brought in line with its cue file or `.srt`, which the test also holds.
- Each video has a page of its own, `/videos/<slug>`, where it is the one video on the page (Google indexes a video only when it is the main content of its page); `/videos` is a hub with no player, and a new video needs a `PAGE_UPDATED` date for its page.
- The site shows no video tied to an old release: the v0.7.0 promo cuts were taken off on 2026-10-25 (their sources were retired from the tree on 2026-12-20 and are in git history), and their old addresses redirect to `/videos` (`next.config.mjs` `redirects()`, pinned by `lib/redirects.test.ts`); retire a release video the same way rather than labelling it as old.

### Re-recording the demos end to end

Done 2026-12-20, and again 2026-12-21 on v0.10.0. In order:

1. Record with `apps/desktop/e2e-native` (`RECORD=1 RECORD_AUDIO=demo.monitor`, one story per proxy so each story's cost reads off `/__usage`; details in "Recording in a Linux cloud session").
2. Convert with `make-demo-videos.mjs` (`ONLY=` is matched against the slug **without** `8-demo-`), then copy to `website/public/demos/`.
3. Measure the new videos with `marketing/reels/tools/detect_captions.py` and `silencedetect`, and put the numbers into `spec.py` (`DEMOS`: durations, caption starts, audible windows).
4. Move each reel cut to the same moment of its step (`python3 cues.py` asserts they lie inside their windows, `sheet.py` shows them), then run `build.py all`.
5. Copy the reels, contact sheets and cue files into `marketing/reels/` and the reels into `website/public/videos/` (`reel-*.jpg` posters retaken at `posterAt`).
6. In `lib/videos.ts` the reels' `moments` and `DEMO_MOMENTS` are the cue files' `start` and `onscreen`.
7. In `lib/seo-core.ts` bump `PAGE_UPDATED` for `/`, `/use-cases/dj`, `/alternatives/adobe-audition`, `/videos` and the demo and reel pages (not the launch video's), and `SITE_UPDATED` to the same day or later (`seo.test.ts` fails when a page is dated after it). `readme.py`'s generated README is older than `marketing/reels/README.md`: copy only its table rows.

Done when the items in "After any re-record or re-cut" below are also complete.

### Re-cutting the launch video

Re-cut after the 2026-12-20 re-recording, and again on 2026-12-21 from the v0.10.0 footage.

- Tools: `marketing/launch-video/tools/` (`launch.py` holds each shot's source time and callout regions; `python3 -I grid.py` shows native frames with a 50 px grid, `launch.py <key> still ...` checks, `render`, then `assemble.sh` and `verify.py`, which need `audioop`: Python 3.12 or older, or `pip install audioop-lts` on 3.13).
- The narrated cuts are remixed from the same narration with `audio.py mix --narration out/narration/narr_<key>.json`; keep each cut's length so that narration still fits.
- The Reddit cut is the site's copy (`seconds`, `posterAt`, `moments` follow its `.srt`; `PAGE_UPDATED` for `/videos/launch-video` is bumped).

### After any re-record or re-cut

A demo re-recorded, or a reel or the launch video re-cut:

- A re-cut is copied to `website/public/videos/` too, with its `lib/videos.ts` entry (`seconds`, poster frame) and, for the launch video, its WebVTT captions (the guard is `lib/videos.test.ts`, described above).
- For a demo, update: `website/lib/demos.ts` (guarded by `lib/demos.test.ts`) and the hand-written durations in the `README.md` demo list, `website/app/press/page.tsx`, `website/lib/blog-posts-*.ts`, `marketing/press-kit.md` and `marketing/social-kit/more.md` (the durations and the YouTube chapters).
- The reels in `marketing/reels/` are cut from those videos at measured times (`marketing/reels/tools/spec.py`), so rebuild them too.

### Archive and media storage

- What is kept: every video, caption, contact sheet, cue or timing file a re-recording or re-cut replaces moves to `marketing/archive/` in the same PR (layout in its README), because a replaced cut is the record of what was published and the scripted ones there are what `lib/originalVideos.test.ts` checks the site never serves again.
- Never delete or empty `marketing/archive/` itself.
- What may go: a whole folder, or a draft that later copy has superseded, deleted outright (not archived) only with the owner's approval, in a PR that also removes every reference to it, repoints every guard test that read it and says so; git history keeps the files.
- The owner approved one such retirement on 2026-12-20: the v0.7.0 promo folder (footage, narration, Remotion edit and finished cuts; `marketing/studio/` replaces its edit), the old `social/` X thread and LinkedIn post, the old Show HN draft in `launch/`, and the narration stub under `demos/` (`demos/narration/README.md` was rewritten on 2026-12-21 for the narrated demo copies, #1146).
- Marketing media is not in git (#939): a re-cut or a new file is listed in `marketing/media.json` with `python3 scripts/marketing-media.py update` and uploaded through the `Media archive` workflow (steps at the top of `.github/workflows/media-archive.yml`), so `lib/videos.test.ts` compares a site copy with its source's digest there; moving a file to `archive/` is moving its line in `media.json`.
- Only a history rewrite would shrink a full clone; a shallow one no longer carries the media.

### Recording in a Linux cloud session

The demos were re-recorded this way on 2026-12-20. The suite starts Xvfb and openbox itself (`run-env.sh`); the rest is set up first.

1. **Packages.** `update-ca-certificates` first (apt goes through the TLS proxy), then `scripts/ci/install-linux-build-deps.sh` (the CI list) plus `webkit2gtk-driver openbox xdotool keyutils fonts-inter xvfb pulseaudio gstreamer1.0-plugins-base gstreamer1.0-plugins-good gstreamer1.0-plugins-bad gstreamer1.0-libav gstreamer1.0-pulseaudio`.
2. **Driver.** `cargo install tauri-driver --version 2.1.0 --locked`; 2.2 needs a newer rustc than the repo pins.
3. **App.** From `apps/desktop`: `CARGO_TARGET_DIR=<dir>/target pnpm tauri build --debug --no-bundle`. The folder has to be named `target`, or the app starts without its templates (the warning at the top of `suite.mjs`). Done when the binary is at `<dir>/target/debug/edytlab-desktop`.
4. **Sound.** A PulseAudio null sink named `demo` on a unix socket, then `PULSE_SERVER=unix:<socket>` and `pactl set-default-sink demo`: `pulseaudio -D --exit-idle-time=-1 --disallow-exit -L "module-native-protocol-unix socket=<socket> auth-anonymous=1" -L "module-null-sink sink_name=demo"`. The recorder reads `RECORD_AUDIO=demo.monitor`.
5. **Proxy, once per story.** A fresh `OUT=<own folder> BUDGET_USD=<cap> PORT=8788 node claude-proxy.mjs` for each story, so the story's cost reads off `http://127.0.0.1:8788/__usage` (done when that usage is saved, before killing the proxy). The reqwest in the app cannot trust the cloud TLS proxy, which is why live Claude calls go through this one over plain http.
6. **Run.** `OUT=<run folder> APP=<the binary> ANTHROPIC_E2E_KEY=<key from the session's secret store> RECORD=1 RECORD_AUDIO=demo.monitor ./run-suite.sh <story-id>` in `apps/desktop/e2e-native`. Afterwards kill `pulseaudio`, `Xvfb`, `openbox`, `tauri-driver`, `WebKitWebDriver` and `edytlab-desktop`, and the proxy. Done when none of them is running. `apps/desktop/e2e-native/record/run-take.sh` does steps 4 to 6 and the cleanup in one command, and `verify-take.py` checks the take's frames, sound and spend (its `README.md`).
7. **Convert.** `DEST=website/public/demos OUT=<run folder> ONLY=<slug> node make-demo-videos.mjs`. A take filmed at device scale 2 (`SCREEN=3300x2200x24 GDK_SCALE=2`, as on 2026-12-21) needs `CROP=3200:1940:0:0 WIDTH=1280 MASK=none`: that crops the status bar (and the version in it) to give the site's 1280x776 frame, so the reels tools still fit. Measured on two real takes (the playhead starting against the sound), the sound runs 0.75 s ahead of the picture with the pulse input opened first, so pass `AV_SKEW=0.75`; a flash-and-tone test with `paplay` reads 1.5 s and does not model the app's path. `ONLY` is the slug without `8-demo-` (the prefix is stripped if given), and the script exits non-zero, listing the valid slugs, when it matches nothing. Done when it exits zero.
8. **A drag from the file manager** (the Apple Lossless clip, `stories/alac.mjs`, id `9-alac-drop`, filmed 2026-12-21 from a `main` build at no cost: a drop loads with no model). Add `pcmanfm` to the packages and a user `dj` (`useradd -m dj`): the file manager runs as that user so its toolbar shows no root warning and the path bar reads `/home/dj/Music`. xdotool holds the button down across the windows, which is a real XDND drag. `ALAC_DRY=1` takes stills of the layout and the aimed pointer; `FM_X`, `FM_Y` and `FM_ICON` move the window and the aim.

### Feature clips

A clip (`kind: "clip"` in `website/lib/videos.ts`) is a short 16:9 video of one feature, made under `marketing/studio/videos/<slug>/` and finished in `marketing/studio/out/<slug>/<slug>-16x9.mp4` with its `.srt` (the burned-in words, converted to `public/videos/<slug>.vtt`); the full take is in `marketing/studio/public/<slug>/`. It goes on the site only once the feature it shows is in the Latest release ("Shipped in", `docs/agents/ci-release.md`), because the footage shows the app as built: the Apple Lossless clip was filmed from `main` after v0.10.0, and its landing screen lists M4A on Linux (#1140), which v0.10.0 does not.
