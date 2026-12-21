# edytlab social videos: index

> **Licence.** The app footage and the plain reels (`reel-*.mp4`) are covered by the repository's MIT licence. The current narration (`audio/` and the `reel-*-narrated.mp4` files, 2026-12-20) was generated with ElevenLabs on the owner's Starter plan, which includes a commercial licence; disclose the synthetic voice where a platform asks. The rest of this note is history: the sound effects in `sfx/` and the old narration clips (now in the archive) were generated with ElevenLabs ([elevenlabs.io](https://elevenlabs.io)) on its free plan. ElevenLabs' terms apply to them: "The free plan does not include a commercial license and cannot be used for any commercial purpose", and a published piece must credit "elevenlabs.io" or "11.ai" in its title ([source](https://elevenlabs.io/docs/help-center/legal/can-i-publish-the-content-i-generate-on-the-platform)). The narrated videos made from those clips are kept for reference only, in [`../archive/`](../archive/README.md) (below); when they are regenerated, do it on a paid plan before any commercial use: `tools/` and `add-narration.sh` rebuild every narrated file from the lines in `transcripts/` and the plain reels.

Vertical 1080x1920, 30 fps H.264 (High, yuv420p, CRF 20) with AAC 48 kHz stereo, cut from the three real DJ demo recordings in `website/public/demos/`, as re-recorded on 2026-12-21 with the real model on the released app. The reels say nothing that changes with a release: no version, tool count, model or provider name, and no analysis reading (see [`../README.md`](../README.md), "Evergreen media rules"). App audio is untouched, normalised to -14 LUFS / -1 dBTP. The reels carry no narration. Their own text (the caption above the app frame, the hook and end cards) is the website's: Inter SemiBold/Bold on its dark tokens (`website/app/globals.css`), the caption on a card with a violet edge like the captions burned into the demos, 4.5:1 contrast or better. Every added element stays 120 px clear of both sides and above the bottom 20 % of the frame, where the platforms put their buttons (the recording itself runs edge to edge). `tools/brand.py` reads the colours from the site and checks the contrast; the font is Debian/Ubuntu's `fonts-inter` (SIL OFL), not copied into the repo.

**Narrated versions (2026-12-20).** Each reel has a `reel-*-narrated.mp4` twin with a voice-over written for today's footage: Roger (`CwhRBWXzGAHq8TQ4Fs17`, premade), `eleven_v4`, one take per line through the ElevenLabs MCP connector (736 characters with the launch cuts). The lines are in `audio/lines.json` (per reel: the cue, the line as sent and any `atempo` used to fit a hook or end card: 1.04 to 1.13), the clips in `audio/<reel>/<cue>.mp3`; `add-narration.sh reel-<name>.mp4 reel-<name>-cues.json audio/<name> reel-<name>-narrated.mp4` rebuilt each one. Every Listen cue is left silent (the app's own playback), each line ends inside its cue (checked with the script's own trailing-silence measure), no line names a number, version, model or reading, and the product name is sent as "Edit Lab". Loudness -14.0 to -14.2 LUFS, true peak -1.1 to -1.5 dBTP. On 2026-12-21 they were rebuilt on the re-cut reels from the same clips; every clip still ends inside its cue. Nobody has listened to them yet.

**Narrated demo copies (2026-12-20).** `demo-dj-{beatmatched-transition,extended-club-intro,mini-mix}-narrated.mp4` are three of the full-length DJ demos from `website/public/demos/` with the same voice and model, for social use (rebuilt 2026-12-21 on the new recordings from the same clips; the one-prompt demo has no narrated copy); the site keeps the plain files. Lines in `audio/demos/lines.json`, clips in `audio/demos/<demo>/`, timing from `demo-*-cues.json` (each line inside `max_seconds`, and before `voice_end` on a Listen cue). Details in [`../demos/narration/README.md`](../demos/narration/README.md).

**Older narration.** The narration clips, transcripts and lines made for the older takes (they say things like "tempo and key" and read out BPM numbers) were moved to [`marketing/archive/reels/2026-10-26-evergreen/narration-old-takes/`](../archive/README.md), and the earlier plain reels, contact sheets and cue files next to them. The lines for the new footage are in `tools/spec.py` (`LINES`, `ES_LINES`), written without numbers or readings; time and check them against `demo-*-cues.json` before any re-narrating, on a paid plan. `sfx/` and `add-narration.sh` stay for that.

## Reels (app audio only)

| File | Length | Size | Loudness | What it is |
|---|---|---|---|---|
| `reel-highlights.mp4` | 1:01.5 (61.5 s) | 5.8 MB | -14.6 LUFS / -3.7 dBTP | The combined highlights reel: hook card, three demos (request typed, plan/result on the timeline, a Listen moment each), end card |
| `reel-beatmatched-transition.mp4` | 0:50.5 (50.5 s) | 4.7 MB | -14.1 LUFS / -1.3 dBTP | One-demo reel: beatmatch and blend two tracks (Midnight Drive into Neon Rush), with both Listen moments |
| `reel-extended-club-intro.mp4` | 0:39.4 (39.4 s) | 3.6 MB | -14.2 LUFS / -2.0 dBTP | One-demo reel: extend Solar Flare's intro, the filter that opens into the drop, a Listen moment |
| `reel-mini-mix.mp4` | 0:42.1 (42.1 s) | 4.1 MB | -14.1 LUFS / -1.2 dBTP | One-demo reel: a three-track mini-mix at 124 BPM, both transitions heard |
| `reel-teaser.mp4` | 0:14.9 (14.9 s) | 1.9 MB | -14.2 LUFS / -1.6 dBTP | Teaser: hook, two fast cuts, the best seconds of the transition, end card |

## Cue files, transcripts, audio

- `reel-*-cues.json`: every moment of a reel with `start`, `end` and `onscreen` text; for a cut from a demo its `source` (demo, caption id, start and end on the demo video), and for a Listen cut `sound`, where the app's sound plays on the reel's timeline (a Listen cut starts at most 0.3 s before the sound and ends inside it). No narration.
- `demo-*-cues.json`: the caption moments of each website demo video, measured on the re-filmed videos: `start`, `end`, `onscreen`, `audio_window` for a Listen, the room each leaves for a voice (`max_seconds` = window minus 0.3 s, `max_words` = floor(`max_seconds` x 2.4), `voice_end` where the app's sound starts) and `narration`, the line written for the old take (see `narration_status`).
- `transcripts.md` and `transcripts/`: moved to the archive with the old takes' narration (see above).
- `sfx/`: whoosh, hit, ding. `audio/`: the 2026-12-20 narration clips and `lines.json`; the old takes' clips are in the archive.
- `add-narration.sh <video.mp4> <cues.json> <audio-dir> <out.mp4>`: lays clips at cue starts, ducks, mixes, normalises, copies the video stream. Use it to re-narrate with the owner's own recordings.
- `reel-*-contact.png`: 12-frame contact sheets of the reels.
- `tools/`: the build scripts (see its README; narration needs `ELEVENLABS_API_KEY` in the environment, a plain build needs nothing).

## Highlights reel, structure

| Time | Cue | Segment | Source (final demo video) |
|---|---|---|---|
| 0.0 to 2.5 s | R01 | hook card |  |
| 2.5 to 7.3 s | R02 | 2 · Beatmatch | `dj-beatmatched-transition.mp4` 51.1 to 55.9 s |
| 7.3 to 12.1 s | R03 | 4 · Blend: crossfade, low-pass on the outgoing track | `dj-beatmatched-transition.mp4` 90.5 to 95.3 s |
| 12.1 to 20.8 s | R04 | Listen: the transition, from 0:12 | `dj-beatmatched-transition.mp4` 118.4 to 127.1 s |
| 20.8 to 25.6 s | R05 | 2 · Extend the intro, then add a filter that opens into the drop | `dj-extended-club-intro.mp4` 48.0 to 52.8 s |
| 25.6 to 30.4 s | R06 | 2 · Extend the intro, then add a filter that opens into the drop | `dj-extended-club-intro.mp4` 59.9 to 64.7 s |
| 30.4 to 39.6 s | R07 | Listen: the low end arrives at the drop (0:31) | `dj-extended-club-intro.mp4` 140.8 to 150.0 s |
| 39.6 to 44.4 s | R08 | 1 · Match every track to one tempo | `dj-mini-mix.mp4` 13.2 to 18.0 s |
| 44.4 to 49.2 s | R09 | 2 · Sequence with 4-bar overlaps | `dj-mini-mix.mp4` 30.6 to 35.4 s |
| 49.2 to 58.5 s | R10 | Listen: Midnight Drive into Solar Flare (0:23) | `dj-mini-mix.mp4` 98.9 to 108.1 s |
| 58.5 to 61.5 s | R11 | end card |  |
