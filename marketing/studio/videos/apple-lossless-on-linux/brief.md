# Brief: Apple Lossless opens on Linux

SOP stage 1. Written 2026-12-20. Approved by the owner on 2026-12-21, with the recommended angle and answers below.

| Field | Value |
|---|---|
| Idea | **#9** in `marketing/video-research-2026.md` section 6, "Apple Lossless just opens" |
| Slug | `apple-lossless-on-linux` |
| The one message | Drop an Apple Lossless `.m4a` into edytlab on Linux and it opens and plays. No converting first. |
| Pillar (`brand-voice.md`) | 4, "Free and open" (Linux is a first-class platform) |
| Audience | Linux users with a music library ripped or bought in Apple Lossless: people who moved from a Mac, collectors who keep lossless files. Second: anyone who has been told "convert it to WAV first". |
| Voice | **No voice** (recommended). A short loop with words on screen; the sound is the file playing. |
| Call to action | One: the download link `https://github.com/laadtushar/edytlab/releases/latest`, in the post (with the unsigned-installer line there, not in the video). End card: `edytlab.com`. |

## Platforms

Frames and lengths from research file section 7.

| Platform | Frame | Length of this cut | Platform maximum |
|---|---|---|---|
| X | 16:9, 1920x1080 | 12-15 s (loops by itself under 60 s) | 140 s without Premium |
| LinkedIn | 16:9 | 12-15 s | 15 min (organic) |
| Website (`/videos/<slug>`, the changelog) | 16:9 with WebVTT captions | 12-15 s | short; poster first, plays on request (`featured-video.tsx`) |
| Reddit, r/linuxaudio (sidebar read on the day), optional | 16:9 | 12-15 s | organic unverified |

## Hook

**Plain hook (research file):** "Apple Lossless files open everywhere." Recommended change: **"Apple Lossless opens on Linux."** The footage shows Linux only, and "everywhere" rests on CI tests for macOS and Windows, not on anything the viewer sees (`marketing/README.md`: say only what is shown). No "now" (it goes stale; evergreen rules).

## Angles

| Rank | Angle | First second | Outline | Why this rank |
|---|---|---|---|---|
| **1 (recommended)** | **The reader's moment** | "You ripped your CDs to Apple Lossless. Then you moved to Linux." | The `.m4a` in a file manager, dragged into the window, the waveform draws, it plays. End: "It just opens." | Starts from a real situation the target viewer has lived, in plain words, like the r/foss music-player post below ("I wanted karaoke lyrics for my FLAC files. That's it."). One detail (CDs, Apple Lossless, Linux), no feature list. |
| 2 | Dry humour | "Yes, the .m4a. On Linux." | Drag, draw, play. | Funny to the people who know the pain, in four words. Risky: "the .m4a" also covers AAC files, which still do not open on Linux (claims row 4). Only with "Apple Lossless" on screen in the same frame. |
| 3 | Pattern interrupt | The file already falling into the window at frame 1, words "Apple Lossless → Linux" | Lands, draws, plays; loop back to the start. | Best as the site's silent-first loop; weakest at saying who it is for. |
| 4 | One honest limit | "Apple Lossless: opens. AAC: convert it first." | Drop both; one plays, the other shows the app's message. | True and useful for r/linuxaudio, where people will ask about AAC. Shows an error in a promo, against `brand-voice.md` "one limit, lightly". Use as a Reddit comment answer, not the video. |

**Hook variant drawn from the references:** "Apple Lossless on Linux. That's it. That's the post." (the r/foss "That's it. That's the reason." shape), or Linear's changelog loop with one line: "Apple Lossless opens on Linux."

**First-person options (owner's call, never written as fact):** "My own library is Apple Lossless, so this one was for me." Only if it is true and the owner says it.

## Footage

| Shot | Source | Status |
|---|---|---|
| A synthetic ALAC `.m4a` fixture | Make with ffmpeg, as the decoder's test fixtures were (`crates/audio-decoder/tests/fixtures/README.md`); synthetic music from `e2e-native/fixtures.mjs` encoded to ALAC. I made one this way for the checks (`ffmpeg ... -c:a alac`, `ffprobe` reads `codec_name=alac`). | **new story** (a fixture step) |
| A file manager window and the drag into edytlab | No story drags a file today (`grep` of `e2e-native/stories` for a drop finds none; Tauri takes native drops, `lib/file-open.ts`). Simulating an XDND drag under Xvfb (xdotool plus a drag source) is untried here. | **new story** after a spike, or **owner** records it on a real Linux desktop |
| The waveform drawing and the track playing | e2e-native, the same as any load | **new story** |
| Not shown: the file picker | On Linux the picker's filter does not list `.m4a` (`lib/importFormats.ts`: `m4a` only where the OS decodes AAC; `docs/agents/formats.md`); #1140 (#1120) lists it from the release after v0.10.0 | n/a on v0.10.0 |
| Not shown (or fixed first): the landing screen's format list | On Linux it reads "wav · mp3 · flac · ogg · opus · aiff" (`EmptyState.tsx:218`, `importFormatNames()`), so dropping an `.m4a` onto it puts a list without m4a in the same frame. Crop it out, or the owner decides to change the list first (owner decision 3 below). | owner decision |

Rules: the release build, scale 2, 30 fps, version masked, a synthetic fixture only (never a real artist's track). No model is needed: the drop loads the file without the assistant (`batch_load`, App.tsx `loadFiles`), so no "real Claude" label is needed on these shots, and none should claim the assistant did it.

## References

| Reference | Pattern | Takeaway | Status |
|---|---|---|---|
| r/foss, "I spent 5 months building a music player because I wanted karaoke lyrics for my FLAC files. That's it. That's the reason.", <https://reddit.com/comments/1vbuzzz> (440 points) | One small, real reason; admits alternatives exist; formats listed plainly (FLAC, ALAC, WAV) | Lossless-library people respond to plain, specific, a bit self-mocking | read (post text) |
| r/ipod, "I built an open source alternative to iTunes called iOpenPod", <https://reddit.com/comments/1rierq6> (531 points) | "Hello iPod users." Addresses the community by name; "You point it at your music folder, and it ... just syncs" | Say what the person does and what happens, in that order | read (post text) |
| r/linuxaudio, "Open source music player for people who still keep a lossless library", <https://reddit.com/comments/1wpjy09> (45 points) | Same app, posted as a feature list | The same app as a feature list scored 45, against 440 for the one-reason post above. Different subreddits, so not a fair test, but it points the same way: lead with the moment | read (post text) |
| r/Gentoo, "Audacity: cannot import m4a (aac)", <https://www.reddit.com/r/Gentoo/comments/j0yzys/> | The error a Linux user meets for `.m4a` in another editor | The pain is real, but it is AAC there. Do not name another product or suggest it cannot open ALAC; show only our file opening | snippet |
| Linear changelog videos (measured in research file section 2a) | A short "now available" loop for one feature | 12-15 s, one line, one action | read (repo) |

## Remotion pieces

- **Audiogram template** (<https://www.remotion.dev/templates/audiogram>): a waveform card for a sound clip. Not used for the app shot (the app's own waveform is real), but its layout suits the site poster if the owner wants one.
- Nothing here needs a Remotion upgrade.

## Owner decisions

1. **Approve the brief and pick an angle.** Recommended: angle 1, "You ripped your CDs to Apple Lossless. Then you moved to Linux."
2. **Who films the drag.** (a) A spike to drive an XDND drag under Xvfb in the e2e-native suite; (b) the owner records 15 s on a real Linux desktop. Recommended: (a) first, half a day at most, then (b) if it fails.
3. **The Linux format list and picker** (#867 leaves the picker to the owner). (a) Change the landing-screen list and the picker to include ALAC on Linux before filming; (b) keep them and crop the list out of frame. Recommended: (a), as its own PR, together with the `load` description fix in `claims.md`, so the app and the video agree. Done as (a) in #1140 (#1120), which ships in the release after v0.10.0.
4. **Hook wording**: "Apple Lossless opens on Linux." instead of the research file's "open everywhere". Recommended: yes.
5. **Voice.** Recommended: none.
6. **A first-person line.** Only if true; the owner's call.
