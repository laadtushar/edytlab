# Marketing assets: manifest

Footage-free assets for the videos, thumbnails, Product Hunt gallery and social posts: a sonic identity, music beds, normalised narration, the story voice lines with word-timed captions, and brand stills. Made 2026-12-20 and 2026-12-21. Every file below was measured, transcribed or looked at; the numbers are in `validation/`. Rejected files are listed at the end and are not committed.

**What is not here.**
- No app screenshot, mock-up or drawn interface. The app appears only in real recordings (SOP stage 3).
- No AI presenter. Draft PR #1117 owns that (`marketing/studio-ai-presenter-experiment/`); none of its files are copied here. Its clip A measures -14.0 LUFS but -0.4 dBTP, so it needs a limiter before use; that is #1117's job.

**The owner still has to listen.** The agent cannot hear. Every audio pick below comes from measurement, a spectrogram and a transcript, so SOP Q14 (the owner's sign-off) applies to all of it.

## Owner decisions this asset set follows (2026-12-21)

1. **LinkedIn opens in the first person.** The LinkedIn cut opens with exactly "I got tired of counting bars, so I made an editor I can just tell." Every other channel stays third person (`scripts/story-scripts.md`, end card).
2. **Remotion.** The free licence applies (individual or company of up to 3 people).
3. **Music.** ElevenLabs music made on the Starter plan is cleared for organic social posts.
   - Credit each bed in that video's `claims.md`: "Music: ElevenLabs Music (Starter plan), cleared for organic social by the owner 2026-12-21."
   - **Organic posts only, not paid ads** (owner decision). No bed goes into a paid ad.
4. **Script lint.** It comes in a separate PR. Until then the C1 and C3 greps were run by hand on every text file here (results at the end).
5. **The three briefs are approved, with no voice** (#1128):
   - one-sentence-transition: "120 BPM and 128 BPM. Played together."
   - edit-from-claude-code: "Claude Code can't hear audio. It can still edit it."
   - apple-lossless-on-linux: "You ripped your CDs to Apple Lossless. Then you moved to Linux." … "It just opens."

   The thumbnails below use those lines. The voiced scripts in `scripts/` are alternates for later narrated cuts.

## Credits

| Account | Before | After | Spent here |
|---|---|---|---|
| ElevenLabs (Starter, 40,000/month) | 21,183 used | 27,220 used | about 6,037. This is the account total, and another session (#1117) may have spent part of it. |
| Higgsfield | 45.52 before the first image (the #1117 session had spent 20 from 65.52) | 33.52 (checked after the last image) | 12.0 (8 images × 1.5) |

ElevenLabs spend by kind, from the `character-cost` headers:

| Kind | Credits |
|---|---|
| Sound effects | 317 |
| Story TTS takes | 600 |
| Localised-line fixes | 152 |
| Isolator | 58 + 58 |
| Voice changer | 58 |

Music returns no cost header. The usage delta puts the 9 successful music generations at about 2,676, roughly 300 each. Scribe, forced alignment and dubbing did not move the usage counter by a measurable amount. The full logs are in `validation/generation-log-*.jsonl`.

## Music beds (`music/`)

Two moods, each in 15, 30 and 60 s, as instrumental loops and as full beds. Generator: ElevenLabs Music, model `music_v2_5`, through a composition plan. The prompts are in `validation/specs/spec-music*.json`.

The moods:
- **pulse**: 128 BPM melodic minimal electronic, tight kick, warm sub, glassy pluck.
- **studio**: 96 BPM warm organic electronic, brushed drums, electric piano, upright-style bass.

Both plans also ask for:
- "sparse midrange that leaves space for a voiceover"
- negatives: vocals, vocal chops, spoken word, EDM drop, distorted bass, cheesy, corporate ukulele

Tempo and key here are prompt words and estimates, so no video may state them (C1).

**Loops** (`*-loop-*.flac`, 48 kHz, 16-bit):
- Each loop is cut bar-exact at the measured tempo: 128.00 and 96.00 BPM, by onset autocorrelation.
- The audio just past the end is crossfaded into the head (equal-power, 10 ms).
- Each loop is gained to -14 LUFS. Where its true peak was above -1.2 dBTP, it went through a 4×-oversampled limiter on a circularly padded copy, so the limiter does not open a seam.
- They are FLAC because an MP3 round trip adds 43 samples, which breaks sample-exact looping.

**Full beds** (`*-full-*.mp3`, 320 kbps, 48 kHz) have their own intros and endings. They are trimmed with a 30 ms fade and normalised the same way.

How to read the loop columns:
- **wrap/p99.9** is the sample step at the wrap point divided by the 99.9th-percentile step inside the file. Under 1 means the wrap is smaller than the file's own normal steps.
- **loopcheck** compares the level step at the wrap with the median step at the same bar phase inside the loop. Pass is ≤ 2 dB.

| File | Source take | Start | I (LUFS) | TP (dBTP) | Samples | wrap/p99.9 | loopcheck (dB) | Vocals (Whisper small, VAD) | Pass |
|---|---|---|---|---|---|---|---|---|---|
| pulse-loop-15.flac | pulse-loopsrc-take2 | 30.011 s | -14.0 | -2.5 | 720,000 | 0.055 | 0.54 | n/a | yes |
| pulse-loop-30.flac | pulse-loopsrc-take2 | 0.011 s | -14.0 | -2.4 | 1,440,000 | 0.028 | 0.17 | n/a | yes |
| pulse-loop-60.flac | pulse-loopsrc-take2 | 0.011 s | -14.0 | -2.4 | 2,880,000 | 0.077 | 0.26 | 0 segments | yes |
| studio-loop-15.flac | studio-60-take1 | 30.022 s | -14.0 | -1.5 | 720,000 | 0.184 | 1.48 | n/a | yes |
| studio-loop-30.flac | studio-60-take1 | 0.022 s | -14.0 | -1.2 | 1,440,000 | n/a | 0.77 | n/a | yes |
| studio-loop-60.flac | studio-60-take1 | 0.022 s | -14.0 | -1.5 | 2,880,000 | 0.029 | 1.41 | 0 segments | yes |
| pulse-full-15.mp3 | pulse-15-take1 | 0 | -14.0 | -1.8 | 15.024 s with MP3 padding | | | 0 segments | yes |
| pulse-full-30.mp3 | pulse-30-take1 | 0 | -14.0 | -1.2 | 30.024 s | | | 0 segments | yes |
| pulse-full-60.mp3 | pulse-60-take1 | 0 | -14.0 | -2.2 | 60.024 s | | | 0 segments | yes |
| studio-full-15.mp3 | studio-15-take2 | 0 | -14.1 | -1.5 | 15.024 s | | | 0 segments | yes |
| studio-full-30.mp3 | studio-30-take1 | 0 | -14.2 | -1.4 | 30.024 s | | | 0 segments | yes |
| studio-full-60.mp3 | studio-60-take2 | 0 | -14.1 | -1.5 | 60.024 s | | | 0 segments | yes |

**Licence:** ElevenLabs Music on the Starter plan, which includes a commercial licence. Cleared for organic posts only, not paid ads (decision 3).

The measurements are in `validation/music-*.jsonl`.

**How to use the beds.**
- Under a voice, sit the bed around -22 LUFS short-term.
- Ride the bed out at the story's turn. The "sound marks the turn" rule is in the storytelling guide.
- **pulse** suits the DJ story; **studio** suits the podcast, MCP and ALAC stories.

## Sonic identity (`sonic/`)

Generator: ElevenLabs Sound Effects, model `eleven_text_to_sound_v3`, prompt influence 0.6, 48 kHz WAV, made 2026-12-20. The prompts are in `validation/specs/spec-sonic.json`.

Processing:
- The lead-in is trimmed to 5 ms before the first sample above -40 dBFS.
- A 20 ms fade is added only if the tail sits above -50 dB.
- Logos and end stings are set to -14 LUFS with true peak ≤ -1 dBTP. UI accents are set to -18 LUFS, peak ≤ -3 dBTP, so they sit under a voice.
- Output is 24-bit WAV.

The rows below give duration, I (LUFS) and TP (dBTP).

**Audio logo** (1.5–3 s):

| File | Duration (s) | I | TP | Cost | Prompt (short) | Notes |
|---|---|---|---|---|---|---|
| logo-a-splice.wav | 2.425 | -14.0 | -3.4 | 25 | tape splice snip, then a two-note chime rising a fifth | **Recommended.** The splice is the edit, which fits the name "edit lab" (unverified until the owner listens). |
| logo-b-stutter.wav | 2.48 | -14.1 | -1.4 | 25 | one note chopped into three stutters, then a soft chord | alternate |
| logo-c-keystroke.wav | 1.896 | -14.0 | -1.4 | 20 | one key press, then a plucked chord blooms | alternate; "you type it" |

**End-card sting:**

| File | Duration (s) | I | TP | Cost | Prompt (short) | Notes |
|---|---|---|---|---|---|---|
| end-a-button.wav | 3.48 | -14.0 | -1.1 | 35 | soft kick on the downbeat, a rising three-note pluck, a warm chord | **Recommended**; Reel B's card uses it |
| end-b-tapestop.wav | 3.48 | -14.0 | -3.1 | 35 | groove tape-stops onto a soft bell | alternate; suits the DJ story |
| end-c-swellhit.wav | 3.353 | -14.2 | -1.4 | 35 | swell into a hit | alternate |

**UI accents** (pass rule: TP ≤ -3 dBTP and I between -22 and -17 LUFS; all 18 pass):

| Set | Files | Duration (s) | I | TP | Cost each | Notes |
|---|---|---|---|---|---|---|
| ui-tick | -1 / -2 / -3 | 0.46 / 0.48 / 0.37 | -20.1 / -21.3 / -20.8 | -3.4 | 5 | Marks the sent prompt (the turn). -1 is a broadband smear on the spectrogram, so use -2 or -3. |
| ui-chip-pop | -1 / -2 / -3 | 0.48 each | -19.9 / -18.7 / -18.2 | -3.4 | 5 | One per listed item |
| ui-cut | -1 / -2 / -3 | 0.37 / 0.34 / 0.34 | -19.7 / -18.5 / -18.2 | -3.4 | 5 | -3 is an abrupt noise block (as prompted) |
| ui-success | -1 / -2 / -3 | 1.0 each | -18.0 | -3.4 / -5.6 / -3.4 | 10 | Export done |
| ui-undo | -1 / -2 / -3 | 0.8 / 0.43 / 0.8 | -18.0 | -3.1 / -3.0 / -3.0 | 8 | Reverse sweep for an undo |
| ui-whoosh | -1 / -2 / -3 | 0.49 / 0.6 / 0.6 | -18.0 / -18.3 / -18.7 | -3.5 / -3.4 / -3.4 | 6 | -1 is faint and low |

**Licence:** ElevenLabs Sound Effects, paid plan, commercial use.

The measurements are in `validation/sonic-build.jsonl`. Spectrograms of every file were inspected.

## Narration, normalised (`narration/`)

There are 97 lines in their original folder layout:
- `demo-narration/` (BT, EI, MM)
- `localized-hooks/` (de, es, fr, hi, pt)
- `videos/01–07/…` (narration drafts and the localised lines for video 01)

Sources:
- These are the takes from the earlier ElevenLabs session: voice Roger `CwhRBWXzGAHq8TQ4Fs17`, `eleven_v4` for English and `eleven_multilingual_v2` for localised lines.
- One take per line was chosen by the lowest transcript error against the script. The full validation of all 341 takes is in `narration/VALIDATION.md`.

Overrides:
- de and es hooks: take 1, because Scribe gives an exact transcript.
- ja: the old hooks fail, and `ja-v2-take2` is the keeper. It is not in this folder because it was not in the selection; see "Not made".
- Hindi passes. Its higher character error rate comes from English loanwords.

**Regenerated lines** (2026-12-21, `eleven_multilingual_v2`, Roger, stability 0.5, similarity 0.75). Transcripts are in `validation/locfix-scribe.jsonl`.
- `videos/01-…/localized/de/l01`: the old take was heard as "Einsatz". The new text, "Ein Satz, ein DJ-Übergang.", gives an exact Scribe v3 transcript.
- `videos/01-…/localized/fr/l03`: the old take was heard as "Edilab". The new take spells the name for the voice as "Édite Lab"; Scribe v3 hears "Edit Lab".

**Method.** Two-pass `loudnorm` could not reach the target on short speech:
- Linear mode is held back by the true peak, so 55 of 55 lines landed between -15 and -22.7 LUFS.
- Dynamic mode undershoots.

So each line got:
1. Gain to -14 LUFS.
2. A 4×-oversampled limiter at -1.5 dBFS (attack 2 ms, release 50 ms), iterated until the **encoded MP3** reads -14 ±0.3 LUFS. The first 93 lines used a limiter at -2 dBFS. The 4 lines that stalled at -14.6 to -14.9 were redone at -1.5 dBFS.

Output is mono MP3, 192 kbps, 48 kHz, with no trimming, so caption timings still hold.

**Result: 97 of 97 pass** (I within -14 ±0.5 LUFS, TP ≤ -1.0 dBTP):
- I ranges from -14.5 to -14.1 LUFS.
- TP ranges from -2.2 to -1.6 dBTP.

Per line: `validation/narration-loudness.json`.

**BT12, re-recorded 2026-12-21.** `demo-narration/dj-beatmatched-transition/BT12` now says "Done: exported, minus fourteen L U F S." with the letters spoken; the old take said "loofs".
- Settings: Roger, `eleven_v4`, stability 0.5, similarity 0.75; two takes. Take 1 is kept: Scribe v3 hears "Done. Exported. Minus 14 LUFS." Take 2 runs the figure and the letters together ("Done. Exported -14LUFS."). The transcripts are in `validation/locfix-scribe.jsonl`.
- Normalised as above: I -14.2 LUFS, TP -1.7 dBTP, 4.20 s (`validation/narration-loudness.json`). Its speech ends at 3.98 s, 0.08 s past the cue's `max_seconds` of 3.9 but inside the 4.2 s cue window (`reels/demo-dj-beatmatched-transition-cues.json`).
- The loudness figure stays by the owner's decision. That is its ledger reason for the C1 evergreen hit: the line describes this one export, not a claim about the app.

## Story voice lines (`voice/story/`)

These are the voiced lines of `scripts/story-scripts.md`:
- Reel B "Remove the ums": b1, b2, b4, b6, plus `b6-short`
- Reel A, the voiced alternate: a1, a2, a3, a5, a6
- The hook bank: mcp-watch, alac-humour, stems-humour, history-humour, endcard

Settings: Roger, `eleven_v4`, stability 0.5, similarity 0.75; two takes each; take 1 was kept for all 14 lines. All are normalised as above. They read -14.2 to -13.8 LUFS, TP -1.7, all pass (`validation/story-voice-loudness.json`).

**Transcripts** (Scribe v3, `validation/story-voice-scribe.jsonl`):
- WER is 0 on every line, apart from two formatting differences:
  - b1: "six" is transcribed as "6:00".
  - history: "realise" is transcribed as "realize".
- `b6-short` is b6 cut after "back." at the forced-alignment time of 3.58 s. Scribe gives "It's one edit, so one undo brings them all back."

**Pacing** (speech span, from forced alignment):

| Line | Speech (s) | | Line | Speech (s) |
|---|---|---|---|---|
| b1 | 2.76 | | a1 | 3.56 |
| b2 | 3.30 | | a2 | 2.98 |
| b4 | 2.46 | | a3 | 2.52 |
| b6 | 4.46 | | a5 | 2.98 |
| | | | a6 | 4.02 |
| mcp-watch | 3.90 | | alac-humour | 6.18 |
| stems-humour | 4.38 | | history-humour | 3.98 |
| endcard | 1.88 | | | |

Reel B reads 2.85 words a second, faster than its planned 11 s window allowed. The script table is re-timed to the takes, and the reel grows to 23.5 s (see the script).

## Captions (`captions/`)

Each story line has two files, made from the ElevenLabs Forced Alignment API (`/v1/forced-alignment`, loss 0.40–0.54):
- `<line>.srt`
- `<line>.words.json` with word start and end times in seconds, for word-by-word captions

The timings match the normalised MP3s, which are not trimmed.

The cues obey SOP Q6:
- at most 42 characters a line
- at most 20 characters a second

Three cues were over 20 cps when timed to speech alone, so they are held on screen up to 40 ms before the next cue. **29 of 29 cues pass** (`validation/caption-check.json`).

## Images (`images/`)

Generator: Higgsfield, model Seedream 5.5 (`auto`), 2k resolution, PNG, 1.5 credits each, made 2026-12-21.

Every prompt ends: "no text, no letters, no numbers, no logos, no user interface, no screens, no people". The palette is taken from `website/app/globals.css`:
- background hsl(240 10% 4%), about #09090b
- primary violet hsl(270 95% 70%), about #b46cfb
- fuchsia-400 #e879f9
- amber-400 #fbbf24

Each image was opened and looked at, at full size and in crops.

**Backgrounds** (`images/backgrounds/`, JPEG q90 at full resolution):

| File | Job | Size | Prompt idea | Looked at |
|---|---|---|---|---|
| waveform-16x9.jpg | cc19d592 | 2720×1536 | one violet waveform ribbon, amber crest, left 45 % empty | pass: no text or marks; the empty left side takes a title |
| waveform-1x1.jpg | d66faf60 | 2048×2048 | the same, lower half | pass |
| waveform-9x16.jpg | fe94f77d | 1536×2720 | the same, across the middle | pass |
| two-waves-meet-16x9.jpg | 7e2d8081 | 2720×1536 | a violet wave and a fuchsia wave merge at an amber spark | pass. It is the DJ story's turn as a picture: two tracks become one |
| two-waves-meet-9x16.jpg | 85ef3c3c | 1536×2720 | the same, vertical | pass |

**Scenes** (`images/scenes/`): stills for the reader's scene, the "situation" beat, with nobody in frame.

| File | Job | Story | Looked at |
|---|---|---|---|
| ironing-board-dj-16x9.jpg | 24913aae | the bedroom DJ (Reel A): a laptop on an ironing board, two speakers, headphones, 1 am lamp light | pass, with a note. The prompt asked for the screen to face away; it faces the camera but is **blank black**. **Never put app UI onto that screen.** Show the app only in real footage. No logo is visible. |
| closet-podcast-16x9.jpg | 42e77252 | the closet podcaster (Reel B situation) | pass. Mic, pop filter, headphones, a laptop side-on with its screen out of view. The mic is shaped like a common USB mic, but no brand mark is visible at full size. The magazine in the foreground is blurred, with nothing legible. |

**Compositions** (`images/*.png`):
- The text was set by the agent in Inter (`InterDisplay-Bold` / `Inter-SemiBold`), so it is spelled exactly. The generator drew no text.
- Colours: white #fafafa, violet #c084fc, muted #a1a1aa.
- Contrast is measured against **every background pixel under each line's box**, and the minimum is reported. WCAG AA for text is 4.5:1.

| File | Size | Use | Words | Min contrast | Pass |
|---|---|---|---|---|---|
| thumb-dj-transition-1280x720.png | 1280×720 | YouTube thumbnail, one-sentence-transition | "120 BPM and 128 BPM." / "Played together." | 17.35 / 6.93 | yes |
| thumb-edit-from-claude-code-1280x720.png | 1280×720 | YouTube thumbnail, edit-from-claude-code | "Claude Code can't hear audio." / "It can still edit it." | 16.9 / 7.09 | yes |
| thumb-apple-lossless-linux-1280x720.png | 1280×720 | YouTube thumbnail, apple-lossless-on-linux | "Apple Lossless on Linux." / "It just opens." | 16.51 / 7.08 | yes |
| endscreen-1920x1080.png | 1920×1080 | YouTube end screen; the lower right is empty for end-screen elements | "An audio editor you talk to." / "edytlab.com" | 17.68 / 7.33 | yes |
| producthunt-gallery-1270x760.png | 1270×760 | Product Hunt gallery, first image | "Tell it the edit." / "Undo any step." | 17.75 / 6.93 | yes |
| square-endcard-1080.png | 1080×1080 | LinkedIn, X and Instagram end card | "An audio editor" / "you talk to." | 17.03 / 6.72 | yes |
| vertical-endcard-1080x1920.png | 1080×1920 | Reels, Shorts and TikTok end card; the text sits above the bottom 20 % UI zone | the same | 17.18 / 6.85 | yes |

The first PH draft's second line sat on the ribbon and measured 1.11:1. It was moved up and resized before saving, so the earlier version does not exist.

Data: `validation/image-contrast.json`.

**Claims behind the words:**

| Words | Source |
|---|---|
| "120 BPM and 128 BPM" | The tempos of the two fixture tracks in the DJ story. This is a C1 hit, allowed under SOP stage 7 ("a fixture's own tempo … is stable"); it is the approved #1128 line. |
| "It can still edit it" | `README.md` "Use edytlab from another agent (MCP server)"; `edytlab-mcp`, ADR 0010 |
| "Apple Lossless on Linux. It just opens." | `website/app/changelog/page.tsx`, line 36 on main: ALAC on every platform |
| "Undo any step." | `docs/tools-reference.md` `revert_to` ("Nothing is deleted") and line 11 ("non-destructive and reversible") |
| "Tell it the edit." / "An audio editor you talk to." | `brand-voice.md` |

**Licence:** generated on the owner's Higgsfield account (plan reported as "ultra"). The agent did not read Higgsfield's terms for commercial use in this session, so the owner should confirm before paid use.

## Storytelling record

The angle, beats and rubric for every voiced piece are in `scripts/story-scripts.md`. It holds:
- Reel B and Reel A, each with three or more angles, the six-beat spine, a claims table and S1–S16
- the hook bank, with five angles for each of MCP, ALAC, stems, history and the end card

The picks are summarised below; the alternates stay in that file.

| Asset | Angle picked | Beats | Why it beat the alternates |
|---|---|---|---|
| Reel B (voice) | Night before ("It's midnight. The episode goes out at six.") | situation → annoyance (but) → turn (so) → payoff ×2 → sign-off (so) | A clock gives the stake; the payoff is the clean clip itself. The list angle (A4) and POV (A7) were rejected. |
| Reel A (voice, alternate) | Wrong first, then fixed | the same spine; the failure is heard (`change_speed` makes the singer sound cartoonish), then undone | The approved cut is no-voice angle 1; this is kept for a narrated version |
| Thumbnails | The approved #1128 angle of each brief, word for word | one line of situation and one of payoff | The briefs chose these with research (below) |
| PH gallery | Promise and safety | the instruction ("Tell it the edit."), then the safety net ("Undo any step.") | The two facts a first-time visitor needs, in seven words |
| End cards | Promise | (none) | `brand-voice.md` line |
| Sonic | Sound marks the turn | `ui-tick` on send, the bed drops out, the result plays alone, `end-a-button` on the card | From the storytelling guide's rule |

**Voice check.** C3 (the banned-phrase grep from the storytelling guide) was run on `scripts/story-scripts.md` and on every on-screen word here: no hits. C1 (the SOP evergreen grep) was run on the same files. The only hits are "120 BPM and 128 BPM" (the fixture's own tempo, ledger reason above) and "128 BPM" in the bed prompts, which are spec files, not media.

## Research: how real creators and indie makers post

These 12 posts were studied for the approved briefs in #1128. The patterns and links come from those briefs' research tables (the agent did not re-open the posts), and they shaped these assets.

| Post | Pattern | Used here |
|---|---|---|
| r/foss, "I spent 5 months building a music player because I wanted karaoke lyrics for my FLAC files. That's it. That's the reason." <https://reddit.com/comments/1vbuzzz> (440 points) | One small real reason, a bit self-mocking | The LinkedIn first-person opener is one plain reason, not a mission |
| r/ipod, "I built an open source alternative to iTunes called iOpenPod" <https://reddit.com/comments/1rierq6> (531) | "You point it at your music folder, and it … just syncs" | "It just opens." |
| r/linuxaudio, the same player posted as a feature list <https://reddit.com/comments/1wpjy09> (45) | The feature list scored a tenth of the one-reason post | Thumbnails carry one moment, never a list |
| r/Gentoo, "Audacity: cannot import m4a (aac)" <https://www.reddit.com/r/Gentoo/comments/j0yzys/> | Real Linux pain, but about AAC | Name no other product; show only our file opening |
| r/ClaudeCode, "Claude code can't read reddit, so i built an MCP…" <https://reddit.com/comments/1yb2j3z> (2,693) | Lead with what Claude Code can't do | The MCP thumbnail's first line |
| Product Hunt, Monet <https://www.producthunt.com/products/monet-5> | A maker's personal frustration, not features | The PH gallery says the instruction, not a feature list |
| Figma Weave reel "Weave tools, now via MCP" <https://www.instagram.com/reel/Db5wP5qAMS5/> (106,009 plays) | Three steps: connect, ask, get it back | Three beats in the no-voice cuts |
| `ahujasid/mcp-for-blender` README <https://github.com/ahujasid/mcp-for-blender> | The one `claude mcp add` line first | The MCP cut puts the command on screen |
| r/ClaudeAI, "Claude Code is insane. My entire self-hosted Netflix is 17 MB." <https://reddit.com/comments/1xzcsdg> (4,754) | One concrete detail in the title, plain voice | One detail per thumbnail |
| r/ClaudeAI, "My game got removed from gamedev subs for using AI…" <https://reddit.com/comments/1xul18m> (3,298) | Open about AI use, with a time span | A founder line stays plain; the fixtures are labelled "AI voices" |
| r/beatmakers, "Claude AI can control Ableton through MCP (is this the end?)" <https://www.reddit.com/r/beatmakers/comments/1s48gpm/> | Musicians fear for the craft | The DJ story ends with "You stay the DJ" |
| Club Ready DJ School, "How to Mix Tracks 20 BPM Apart" <https://www.tiktok.com/@clubready.djschool/video/7715061834642312469> and the reel "From 100 BPM to 128 BPM!" <https://www.instagram.com/reel/DfXf-mCRNS6/> | Name the tempo gap a DJ recognises | The DJ thumbnail's first line |

## Template and tool sources

| Source | What it gave |
|---|---|
| Remotion TikTok template <https://www.remotion.dev/templates/tiktok> and Popping Word Captions <https://www.remotion.dev/elements/captions/popping-word-captions/> | The `captions/*.words.json` shape (word, start, end) feeds word-by-word captions with no Whisper pass at render time |
| Remotion Audiogram <https://www.remotion.dev/templates/audiogram> | The waveform backgrounds leave space for an audiogram bar over the narration |
| Remotion On-screen Messages <https://www.remotion.dev/elements/storytelling/on-screen-messages/> | The chat-style turn in Reel B (the typed prompt) |
| ElevenLabs Forced Alignment <https://elevenlabs.io/docs/capabilities/forced-alignment> | The captions |
| Storytelling skills vetted for the guide: vargHQ video-script <https://github.com/vargHQ/skills/blob/75f4575491fefad0afcc718e1d042ea3c2af160c/video-script/SKILL.md>, the marketingskills AI-tells list <https://github.com/coreyhaines31/marketingskills/blob/90606af73c0848bc7d86e011a2e305c83961e0b3/skills/copywriting/references/ai-tells.md>, hook-writer <https://github.com/social-media-skills/skills/blob/f28cef2b7067ec64e79c9d85421c022c06659e03/skills/hook-writer/SKILL.md>, technical-video-script <https://github.com/samber/developer-relations-skills/blob/2b1c9c90204bf3feafff44060962861984aa8a9a/skills/technical-video-script/SKILL.md> | The angle menu, the six-beat spine and the C3 list behind the scripts |

Higgsfield presets (Marketing Studio, product-shot, motion, Ads Studio story presets) were not used. Each is built around a product shot or an avatar. Here the product is software, which may appear only in real footage, and avatars belong to #1117.

## ElevenLabs features tried

Each feature was tried on real material from this repo. The cost is the `character-cost` header.

| Feature | What it does | Test | Cost | Measured result | Keep or drop |
|---|---|---|---|---|---|
| Forced Alignment (`/v1/forced-alignment`) | Word timings for known text | 14 story takes | not measurable in usage | Every word timed; loss 0.40–0.54; 29 caption cues built, all pass Q6 | **Keep.** It is the caption source for every voiced video. |
| Voice Isolator (`/v1/audio-isolation`) | Strips noise and music from speech | Reel B b6 mixed with crowd noise and typing at 0 dB and 5 dB SNR (`mix.py`) | 58 per 5.8 s | Noise floor in a pause: -2.4 → -61.5 dB (0 dB SNR) and -5.8 → -66.1 dB (5 dB). Magnitude-spectrum SNR: 2.9 → 9.9 dB and 6.6 → 10.6 dB. Waveform SI-SDR got **worse** (-0.0 → -12.1 dB), because the output is resynthesised and its phase differs from the input. Scribe: at 5 dB SNR the transcript is exact; at 0 dB it heard "one error" for "one edit". | **Keep** for cleaning a real room recording at moderate noise (for example the owner's own voice for a founder clip). Do not use it at 0 dB SNR, where it changed a word. |
| Voice Changer (`/v1/speech-to-speech`, `eleven_multilingual_sts_v2`) | Re-voices a recording and keeps its timing | b6 (Roger) → Chris | 58 per 5.8 s | Duration 5.80 → 5.85 s; 93 % of 10 ms frames agree on voiced/silent; Scribe exact | **Keep as a tool, not an asset.** The owner could read a line to the timing a cut needs, then convert it to the series voice. Not used here, and no file committed. |
| Dubbing (`/v1/dubbing`, en → es) | Translates and re-voices | b6 | not measurable in usage (expected 7.6 s of processing) | Duration kept (5.85 s). Scribe: "Es una sola edición con deshacer. Vuelve todo, duerme ya." ("It's one single edit with undo. Everything comes back, sleep now.") The "one undo" detail is lost. | **Drop for claim lines.** It paraphrases, and a claim must say exactly what the tool does. The `localized-hooks` method (a written translation, then TTS, then Scribe) stays. |
| Text to Dialogue | Several voices in one take | read the docs; reviewed the earlier `el/out/explainer/two-voice-explainer` | none | That explainer has AI voices speaking as users ("I've been trying this audio editor…") | **Drop.** It invents users, which `brand-voice.md` forbids. |
| Voice design | A new voice from a description | read the docs | none | The series voice is fixed (Roger), and a new voice would split the brand | **Drop for now.** |
| Studio / Projects | Long-form narration editor | read the docs | none | Our lines are short and validated one by one | **Drop.** |
| Creative image (`gpt-image-2.5-sunburst`) | Image generation | estimate only | 190 per image (USD 0.038) | Not generated. Higgsfield Seedream gives the same kind of image for 1.5 Higgsfield credits. | **Drop**, on cost. |
| Creative video (`bytedance-seedance-v2.5`) | Text-to-video | estimate only | **8,670 per clip** (USD 1.73) | Not generated. One clip would use 65 % of what is left this month. | **Drop.** The product appears only in real footage, and abstract motion is cheaper in Remotion. |
| Music (`music_v2_5`, composition plan) | Music | used above | about 300 per take | 9 takes; 1 rejected (unsteady tempo) | **Keep**, for organic posts only, not paid ads (decision 3). |
| Sound Effects v3 | SFX | used above | 5–35 each | 25 takes; 1 rejected | **Keep.** |
| Scribe v3 | Transcription | used for every check | not measurable in usage | It caught the mispronounced brand name in fr l03 ("Edilab") and the de l01 "Einsatz" | **Keep** as the transcript gate. |

## Ideas not yet made (with costs)

| Idea | Cost estimate | Blocked on |
|---|---|---|
| Audiogram cuts of the five hooks: the waveform background, the voice line and popping captions, rendered in Remotion | 0 credits; render time only | A Remotion project in the studio (SOP stage 4) |
| A "two waves meet" motion loop (5 s) for the DJ cut's turn, as a Remotion shader or SVG animation of `two-waves-meet` | 0 credits | Same |
| A vertical version of the ALAC thumbnail, and a square version of the MCP thumbnail | 0 credits (composited from the backgrounds here) | Which channels the owner posts on first |
| The `ja` localised hook folded into `narration/localized-hooks/` from `ja-v2-take2` | 0 credits (it exists in the earlier session's output) | A Japanese reviewer, because Scribe and Whisper disagree on it |
| A founder clip in the owner's own voice, cleaned with Voice Isolator | about 10 credits per second | The owner recording it |
| More moods (a "late night lo-fi" bed for the podcast story) | about 300 credits per take × 3 lengths | Need |
| Higgsfield motion of the scenes (the lamp flickers, the waveform glows) | estimate first; a Seedance video is not covered by the trial | Budget decision |

## Rejected (not committed)

| Item | Why |
|---|---|
| `music/studio-15-take1` | The tempo is unsteady: its two halves measure 91.75 and 96.95 BPM, and I is -22.9 LUFS. Replaced by take 2. |
| `pulse-60-take1` as a loop | Its outro fades about 15 dB. It is used as `pulse-full-60` only. |
| `studio-loop-30` from bar 9 (start 15.022 s) | loopcheck 3.5 dB. Rebuilt from bar 1: 0.77 dB. |
| `sonic/logo-d-reverse` | The source tail was cut off (-35.4 dB at the end) and the 895 ms lead had to be trimmed. |
| The old `el/out/sonic/*` (20 files) | An older SFX model; many peak above 0 dBTP. Superseded by `sonic/`. |
| The old `el/out/music-draft/*` (9 beds) | Not loop-cut, not measured. Superseded by `music/`. |
| `el/out/hook-variants` h01–h15 | Slogan lines in three voices. Superseded by the story hook bank in `scripts/`. |
| `el/out/explainer/two-voice-explainer` | AI voices speak as users (brand rule). |
| fr l03 "a" takes (regeneration) | Scribe still heard "Edilab" |
| Higgsfield job 73ea88d7 (`two-waves-meet` 1:1) | It came out as one flat ribbon with no meeting point, in a different style from the set. 1.5 credits spent. |
| Isolator, voice-changer and dubbing test outputs | Tests, not assets |
| `hf/` (presenter p0, p1, cameo) and `el/out/ai-presenter` | Owned by #1117 |
