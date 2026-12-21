# Story scripts for the reels (voice lines, on-screen words, sound cues)

Written 2026-12-21 to the storytelling direction (`video-sop.md` stage 2a draft: three angles, one person with one detail, the six-beat spine, the payoff heard or seen, the banned-phrase list) and `brand-voice.md`. Every product claim links its source line in `docs/tools-reference.md` or `README.md` on main at `2bd85e0d`. The people are the viewer ("you") or a scenario, never a quoted user. The fixture audio is labelled on screen as "test audio · AI voices". The AI presenter hook is owned by draft PR #1117 and is not scripted here.

Voice: Roger (`CwhRBWXzGAHq8TQ4Fs17`), `eleven_v4`, stability 0.5, similarity 0.75, no SSML, no delivery tag (pauses come from punctuation). Takes, transcripts and pacing: `../MANIFEST.md`, "Story voice lines".

Sound column names files in `../sonic/` and `../music/`. The owner listens before anything ships (SOP Q14): the agent cannot hear.

---

## Reel B: "Remove the ums" (9:16, about 23.5 s)

**Person:** you, the podcaster. **Detail:** your co-host says "um" like it's punctuation.
**Footage:** the app with the `podcast-small-balcony` part 1 take 2 fixture (two AI voices, a gardening show), transcript made after the speech model download (shown once), `remove_fillers` reporting first, then applying, then playback.

| # | Angle | One line | Verdict |
|---|---|---|---|
| A1 | Night before | "It's midnight. The episode goes out at six." | **picked**: the clock gives the stake, and the payoff is the same clip played clean |
| A3 | Before / after you can hear | four raw seconds with two ums, a beat of silence, the same four seconds clean | kept as the payoff inside A1 |
| A4 | Things you stopped doing | "Stopped scrubbing for 'um'. Stopped nudging every cut by hand." | rejected: a list, no clock, and the payoff is a claim rather than a sound |
| A7 | POV | "POV: your co-host says 'um' like it's punctuation." | rejected as the spine, kept as the annoyance line (it is the specific detail) |

Why A1: the most specific stake (a time), the annoyance is heard in the fixture itself, and the payoff is the app's own render of the same take.

| Time | Beat | Footage | On screen | Voice | Sound |
|---|---|---|---|---|---|
| 0.0–3.0 | Situation | the app, the long fixture waveform | 12:00 AM · OUT AT 6 | "It's midnight. The episode goes out at six." | bed `studio-full-30` in at -22 under voice |
| 3.0–6.9 | Annoyance (but) | the transcript, fillers highlighted word by word | test audio · AI voices | "But your co-host says 'um' like it's punctuation." | 2 s of raw fixture, bed ducked |
| 6.9–9.4 | Turn (so) | composer typed at real speed: "Find the ums and uhs. Show me before you cut anything." | (none) | (none) | `ui-tick` on send; the bed drops out |
| 9.4–12.4 | Payoff 1 | the reply lists each filler, nothing changed yet | IT LISTS THEM FIRST | "It shows you every one before it cuts." | `ui-chip-pop` per listed item, low |
| 12.4–18.9 | Payoff 2 | "apply"; one step chip; play the same four seconds | (none) | (none) | **the cleaned clip, app playback, alone** |
| 18.9–23.5 | Sign-off (so) | end card | edytlab · edit lab | "It's one edit, so one undo brings them all back. Go to bed." | bed back in; `end-a-button` on the card |

Voice, measured (forced alignment on the chosen takes, `../captions/reel-b-*.words.json`): b1 2.76 s, b2 3.30 s, b4 2.46 s, b6 4.46 s of speech, 37 words (as the aligner splits them) in 12.98 s = 2.85 w/s, so the planned 11 s window did not fit. The timings above are re-cut to the measured takes (about 23.5 s in all, each voice row starts 0.1 s into its window). The rule written before the takes ("over 2.4 w/s, drop 'Go to bed.' first") would drop the line that closes the midnight stake, so it stays and the reel grows by 1.5 s. If the edit must stay at 22 s, use `../voice/story/reel-b/b6-short.mp3` (cut after "back." at 3.58 s; Scribe v3: "It's one edit, so one undo brings them all back.") and end the card at 22.0.

Claims:

| Claim | Source |
|---|---|
| Lists the fillers first, changes nothing until asked; removal is one undoable edit | `docs/tools-reference.md:1039` (`remove_fillers`: "Reports by default without changing anything … says what it found and waits"; "in one undoable edit") |
| Needs a transcript made on this computer after a one-time download | `docs/tools-reference.md:1413` (`transcribe`: "on this computer"); `README.md:36` |
| One undo brings it back | `docs/tools-reference.md:1191` (`revert_to`: "Nothing is deleted"); `:11` ("non-destructive and reversible") |
| Midnight, six, the co-host | the viewer's scene, not a product claim |

Self-check (S1–S16): S1 yes · S2 yes (co-host's "um") · S3 but / so / so · S4 yes (a time and a habit) · S5 to check on the render · S6 yes (payoff 2 plays the clean clip) · S7 yes · S8 yes · S9 measured per take · S10 `ui-tick` + bed drop · S11 C1 clean, C3 clean · S12 three rows · S13 yes · S14 one thing to do ("go to bed"), no limit · S15 read by ElevenLabs, see MANIFEST · S16 the on-screen words alone carry it.

---

## Reel A: "Describe it. Hear it." (9:16, about 28 s): voiced alternate

**Status:** the owner approved the brief `marketing/studio/videos/one-sentence-transition/brief.md` (#1128) with its angle 1, "before/after, sound first", and **no voice**. That approved cut opens on the clash with the words "120 BPM and 128 BPM. Played together." and lets the app's playback carry the rest. The voiced script below is an alternate for a later narrated version (the brief says a voice "is optional later"); it is not the cut to build now. Its on-screen column works muted, so the approved no-voice cut can reuse the TWO TRACKS / WRONG WAY / KEEP ITS PITCH cards if the editor wants them.

**Person:** you, the bedroom DJ. **Detail:** your set starts in an hour.
**Footage:** the `dj-beatmatched-transition` story (Neon Rush and Midnight Drive, synthetic fixtures), plus one wrong first attempt with `change_speed`, undone.

| # | Angle | One line | Verdict |
|---|---|---|---|
| A5 | Wrong first, then fixed | "Speed one up and the singer goes cartoon." | **picked**: the failure is audible and the fix is the app's point (stretch keeps pitch) |
| A2 | "How did you do that?" | "Your friend asks who beatmatched this. Nobody did. You typed it." | rejected: needs a second voice we would invent, and "nobody did" oversells |
| A8 | Old way vs new way, timelapse | left: a manual stretch at 20× with a badge; right: one sentence in real time | parked for the 16:9 LinkedIn cut |
| A1 | Night before | "Your set's in an hour." | used as the situation line inside A5 |

| Time | Beat | Footage | On screen | Voice | Sound |
|---|---|---|---|---|---|
| 0.0–3.0 | Situation | two tracks loaded | TWO TRACKS · TWO TEMPOS | "Your set's in an hour. These two won't sit at the same tempo." | Midnight Drive, app playback |
| 3.0–6.5 | Annoyance (so) | both play together, unmatched | (none) | "Play them together and the kicks trip over each other." | the flam, 1.5 s |
| 6.5–11.0 | Attempt (but) | `change_speed` on Neon Rush; play | WRONG WAY | "Speed one up and the singer goes cartoon." | the chipmunk vocal, 1.5 s |
| 11.0–14.5 | Turn (until) | undo; composer at real speed: "Bring Neon Rush to Midnight Drive's tempo, keep its pitch, start it under the last 8 bars." | KEEP ITS PITCH | (none) | `ui-undo`, then `ui-tick` on send, 0.4 s near-silence |
| 14.5–25.0 | Payoff | stretch, move, low-pass and fade appear as steps; play the blend | real app · real Claude | "Same pitch. In under the last eight bars." then nothing | **the blend, app playback, never sped up** |
| 25.0–28.0 | Sign-off | end card | edytlab · edit lab | "It's for prep, not for playing live. You're still the DJ." | `end-a-button` |

Voice: 45 words over about 17 s of voice window.

Claims:

| Claim | Source |
|---|---|
| Speeding up moves the pitch (the wrong way) | `docs/tools-reference.md:271` (`change_speed`: "without pitch preservation") |
| Matched to the other's tempo, keeping its pitch | `docs/tools-reference.md:1399` (`time_stretch`: "keeping its pitch") |
| Starts under the last 8 bars; low-pass and fade on the way out | `README.md:45`; `docs/tools-reference.md:1390` (`time_shift`), `:799` (`low_pass_filter`), `:351` (`crossfade`) |
| Undo of the wrong attempt | `docs/tools-reference.md:1191` (`revert_to`) |
| For prep, not live | `marketing/README.md` accuracy rules ("It edits files. Live decks and controllers are on the post-v1 roadmap") |

Self-check: S1–S4 yes (so / but / until) · S7 yes · S10 `ui-tick` + near-silence · S11 C1: "8 bars" is the prompt text on screen and a fixture fact, stable (ledger reason); C3 clean · S14 one limit (prep, not live), said warmly.

---

## Hook bank (first words on screen and in the voice, 0–3 s)

Each piece has five angles. The pick is marked; the reason follows. All are for real footage that exists or is listed in `video-research-2026.md` section 6. Lines that need a release feature say so.

### Edit audio from Claude Code or Claude Desktop (MCP, `edytlab-mcp`)

**Approved (#1128, `edit-from-claude-code/brief.md`): angle 1, "Claude Code can't hear audio. It can still edit it.", no voice.** The lines below are alternates for posts and later cuts.

| Angle | Line |
|---|---|
| Contrarian | "You don't need to open an audio editor to edit audio." |
| Before / after | "Terminal on the left. The project, changed, on the right." |
| Watch me | "Watch Claude Code trim this podcast intro without opening the app." |
| One-sentence promise | "Ask Claude Code for the edit. Open the project and hear it." |
| Dry humour | "Your coding agent has opinions about your podcast now." |

**Alternate pick: watch me** (the approved brief's line wins for the video). It names what the viewer will see in the next 10 s and the footage proves it. Rejected: the contrarian line oversells (you open the app to listen); the humour line implies the agent judges audio, which it does not. Claim: `README.md:96` ("serves edytlab's audio tools over stdio MCP … makes no network request and needs no API key").

### Apple Lossless opens on Linux

**Approved (#1128, `apple-lossless-on-linux/brief.md`): angle 1, "You ripped your CDs to Apple Lossless. Then you moved to Linux.", ending "It just opens.", no voice.** The lines below are alternates for posts.

| Angle | Line |
|---|---|
| Contrarian | "Your Apple Lossless library isn't stuck on a Mac." |
| Before / after | "Drag in an Apple Lossless file. It plays." |
| Watch me | "Watch this .m4a open on Linux." |
| One-sentence promise | "Apple Lossless files open on Linux now, by drag and drop." |
| Dry humour | "Linux user, Apple Lossless library. This one's for both of you." |

**Alternate pick: dry humour**, with "Drag it in. It plays." as the second line (for a post; the approved video has no voice). The identity is narrow (the guide's "identity, narrowly"), it is warm, and the drop-and-play shot is the proof. Rejected: "watch me" is flat; the contrarian line implies a platform fight. Claim: `website/app/changelog/page.tsx:36` ("Apple Lossless (ALAC) M4A files import on every platform, Linux included"); say only drag-and-drop or by name, not the picker (`video-research-2026.md` idea 9).

### Split into stems on your computer

| Angle | Line |
|---|---|
| Contrarian | "You don't need to upload a song to split it." |
| Before / after | "One mix in. Vocals, drums, bass and the rest out." |
| Watch me | "Watch me pull the vocal out of this demo. Then hear what's left." |
| One-sentence promise | "Split a track into four stems on your own computer." |
| Dry humour | "The drummer wants the drums louder. Fine. Here are just the drums." |

**Pick: dry humour.** A person and a stake in one line, and soloing the drums is the payoff on screen. The caption says "stems are estimates". Rejected: "watch me pull the vocal out" promises isolation quality we may not claim. Claim: `docs/tools-reference.md:1220` (`separate_stems`: "on this computer … Stems are estimates").

### Try three versions, keep one (the history)

| Angle | Line |
|---|---|
| Contrarian | "Undo shouldn't make you choose." |
| Before / after | "Version one. Version two. Version three. All still there." |
| Watch me | "Watch me try three fades and keep the second." |
| One-sentence promise | "Try a version, go back, try another. Nothing gets thrown away." |
| Dry humour | "You liked the second take. You realise this after making the fifth." |

**Pick: dry humour.** It is the reader's own moment and the history graph answers it on screen. Rejected: the before/after is a fragment drumbeat (C3). Claim: `docs/tools-reference.md:1191` (`revert_to`: "every node after it is kept").

### The end card line (every reel)

| Angle | Line |
|---|---|
| Promise | "An audio editor you talk to." |
| Instruction | "Say the edit. Hear it. Undo it if you like." |
| Humour | "Your ears do the last step." |

**Pick: "An audio editor you talk to."** It is the line `brand-voice.md` already uses, and it says what the thing is in six words. Rejected: the instruction is a fragment drumbeat; the humour line needs context. LinkedIn only (owner, 2026-12-21): the LinkedIn cut opens in the first person with exactly "I got tired of counting bars, so I made an editor I can just tell." and still ends on this card line. Every other channel stays third person.
