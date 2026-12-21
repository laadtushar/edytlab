# Video SOP: how every edytlab marketing video is made

The procedure for every demo, reel, launch cut, feature short and tutorial. The reasons, sources and the ideas list are in [`video-research-2026.md`](video-research-2026.md). The rules this SOP enforces and does not repeat: [`README.md`](README.md) "Evergreen media rules" and "The accuracy rules", [`brand-voice.md`](brand-voice.md), and `docs/agents/website.md` "Videos". Where this file and those disagree, those win; fix this file.

## Who decides

| Decision | Owner | Agent |
|---|---|---|
| Which ideas get made, and in what order | decides | proposes from the research file's list |
| A first-person line, the founder's face or voice, a hook that speaks for the owner | decides, or records it | never writes one as fact |
| The narration voice for the series, and whether a cut has a voice at all | picks from 2-3 samples | makes the samples |
| Any music that is not synthesised or cut from the app's own fixtures | decides (licence); ElevenLabs Music (Starter) is decided: organic posts only, not paid ads | defaults to none |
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

Find the story first (2a), then write `script.md` as a shot table (time, footage source, on-screen words, voice line, sound) and `claims.md`: one row per claim on screen or in the voice, naming where it is true (a doc, a test, a command, the take itself). Then:

- Words on screen: two lines at most, 42 characters per line, at most 20 characters per second on screen.
- Voice: at most 2.4 words per second of the voice window (2.2 for a calm read), ending 0.3 s before the app's own sound.
- Run the evergreen check and the voice check on the script and ledger (stage 7, commands C1 and C3).

**Done when:** every on-screen word and voice line has a ledger row, C1 and C3 print nothing, and no claim depends on what a detector or model reported (key, tempo, loudness, a parameter it chose).

### 2a. Story

Write the script as a story before the shot table and the ledger are final. Every asset tells one small story: one person, one evening, one annoying job, and the moment it stops being annoying. The app is how the story turns, and it is never the hero. A feature tour, a list of tools or a logo sting is not a story. This applies to every asset with words in it (videos, reels, the launch cut, LinkedIn posts and captions); `brand-voice.md` and the README accuracy and evergreen rules win where they disagree.

**Done when:** at least three angles were drafted and one was picked, with the reason written in `brief.md`; the script fits the spine (2a-3); every rubric line (2a-8) is a yes; and every claim has a row in `claims.md`.

#### 2a-1. Draft three angles, then pick one

Before writing any lines, write the asset's one moment as **three different angles from the menu**, one line each, in `brief.md`. Pick the one with the most specific annoyance and the payoff that shows best on screen, and write one sentence saying why. If two drafts share your first idea, throw it away: the first idea is usually the one everyone else would write.

| # | Angle | The shape | One-line example for edytlab |
|---|---|---|---|
| A1 | **Night before** | a deadline, a clock, one job left | "It's 11:40. The episode goes out at six. There's a laptop fan under every answer." |
| A2 | **"How did you do that?"** | a friend reacts to the result; then you show how | "My co-host asked who I paid to edit this week. Nobody. I typed one sentence." |
| A3 | **Before / after you can hear** | the same few seconds, played twice | Four seconds of the raw answer with the hum and an "um", a cut to silence, then the same four seconds cleaned. |
| A4 | **Things I stopped doing** | a short list of chores that are gone; the last one is the payoff | "Stopped scrubbing for 'um'. Stopped nudging tempo sliders. Stopped exporting three times to check the level." |
| A5 | **Wrong first, then fixed** | the obvious fix fails on screen, then the real one works | Slowing a track down so it matches, and its pitch sags with it. Then "keep its pitch". |
| A6 | **The friend who doesn't believe it** | a doubt said out loud; the screen answers it | "'An AI editing my audio? It'll wreck it.' It shows each step first, and every step can be undone." |
| A7 | **POV** | the viewer *is* the person, in second person | "POV: you recorded the whole interview with the window open." |
| A8 | **Old way vs new way, timelapse** | split screen: the old way sped up and badged, the new way at real speed | Left: an hour of hand edits at 30× (with the "30× speed" badge). Right: one typed request, played in real time. |

Rules for every angle:

- **The scene belongs to the reader ("you") or is a named scenario, never a made-up customer.** No invented quote, user, review or result. A2 and A6 voice a *type* of person ("my co-host", "the friend who…") inside the viewer's own scene. A line that sounds like a real testimonial needs the owner's say-so ("Who decides").
- **A8 badges every sped-up stretch** (stage 4), and the app's own playback is never sped up (stage 6).
- **A3 plays the app's own audio as the proof.** Say nothing over it.

#### 2a-2. The cast

Pick one person per asset, and keep the cast steady across a series so viewers recognise them. Each person has **one specific detail** that makes them real. Write them in second person or as a scenario, never as a quote from a real user. Every job below is one the app supports; the claim each depends on goes in `claims.md`.

| Who | The one detail | Their job in the app |
|---|---|---|
| The podcaster with a closet studio | records in a wardrobe between the winter coats; the guest calls in from a café | long pauses, "um"s, a guest's room noise, the level podcast apps expect |
| The bedroom DJ | laptop on the ironing board, headphones with one dead ear cup | two tracks at different tempos, a blend under the last bars, an export for streaming |
| The audiobook narrator | re-records chapter three because the radiator ticks | an ACX check before upload, room noise learned from a quiet stretch |
| The interview editor | the client sent the interview as a voice memo, recorded on a table next to a coffee grinder | noise from a stretch of room tone, speakers split onto their own tracks |
| The two-host show | one host always talks over the other's laugh | who spoke when, each voice on its own track for its own level |
| The YouTuber with background music | the music drowns the voiceover every time they hit play | music that ducks under speech and comes back up in the gaps |

The podcaster and the DJ are the main characters, because the demos and the brand voice already speak to them. Bring in the others one asset at a time.

#### 2a-3. The spine of a 15-45 s cut

Six beats. Between any two beats, the honest joining word is **but**, **so** or **until**. If the only word that fits is "and then", the two beats are a list: cut one, or give the second a reason to follow the first.

| Beat | 15 s cut | 30 s cut | 45 s cut | What it does | Picture |
|---|---|---|---|---|---|
| 1. Situation | 0-3 s | 0-3 s | 0-4 s | who, where, the clock. This is the hook (2a-4) | on-screen words by 0.5 s |
| 2. Annoyance | 3-6 s | 3-8 s | 4-12 s | the one real, specific pain | the waveform, the hand-scrubbing, the flam |
| 3. Attempt | (skip) | 8-13 s | 12-20 s | the obvious fix, and why it fails | the pitch sagging, the audible splice |
| 4. Turn | 6-9 s | 13-17 s | 20-26 s | you type one plain sentence | the composer, at real speed |
| 5. Payoff on screen | 9-13 s | 17-27 s | 26-40 s | the app does it and shows each step; **you hear the result** | app playback, the hero sound |
| 6. Sign-off | 13-15 s | 27-30 s | 40-45 s | one limit or one thing to do, said warmly; then cut | the end card, held long enough to read |

- **Product by 3 s** (stage 4 motion kit): in a 30 s cut the app can show inside beat 2, as the annoyance happening in its timeline.
- **The payoff is something heard or seen, never a claim said out loud.** "It's clean now" is not a payoff. Four seconds of the clean answer is.
- **Stop right after the payoff.** No recap, no "and that's it", no wind-down.
- **Word budget:** at most 2.4 words a second of voice window (stage 2), so a voice that ran the whole cut would carry at most 36 words in 15 s, 72 in 30 s and 108 in 45 s. It never runs the whole cut: take off the turn, the app's own sound and the 0.3 s before it. A 30 s cut with a silent turn and an audible payoff has about 16-18 s of voice window, so 38-43 words at most.

#### 2a-4. Honest hooks

The hook is the first 0.5-3 s: what is on screen, the first words on screen and the first spoken words. It is a promise the payoff must keep. **Take the hook from the true material of the cut.** If the hook promises a result, show that result inside the same cut.

| Pattern | Example | It fails when |
|---|---|---|
| Middle of the scene | "11:40 pm. Episode out at six." | it opens with backstory instead of the moment |
| The exact annoyance | "Minute fourteen of fifty-two, still deleting 'um'." | the pain is generic ("editing is hard") |
| Result first | open on the finished blend playing, then "here's how" | the result shown is not the one the cut makes |
| Identity, narrowly | "If you record in a wardrobe, this is for you." | it calls out "creators" or "everyone" |
| The question they'd really ask | "Can I match these two without the pitch moving?" | the question is a setup for a claim ("The result?") |
| Before/after you can hear | four raw seconds, then the same four clean | the "after" is not the app's own render of the same take |

Never: "you won't believe", "nobody talks about this", "the secret to", "I'm going to get hate for this", or a number the cut does not prove.

**Muted and sound-on together.** The on-screen words carry the hook for muted viewers. The voice adds the stake or the feeling. Do not read the caption aloud word for word: a viewer cannot read and listen to the same words at once.

#### 2a-5. Sound carries the story

The agent cannot hear the cut. Every sound decision below is written into the script's sound column and checked by the owner (Q14).

- **The turn has a sound cue.** At beat 4, one synthesised cue from `launch-video/tools/sfx.py` (its `tick`, as the request is sent) or a hard drop to near-silence for 0.3-0.5 s just before the app's playback. Use one cue only, and keep it under the app's own sound.
- **The payoff is the app's own audio, played straight.** Nothing talks over it, and the narration ends at least 0.3 s before it (stage 5). In A3 and A5 the cut *is* the story: raw, a beat of silence, then fixed.
- **Music is optional and never third-party** unless the owner chose it (stage 6). If a bed is used, it drops out at the turn and comes back after the payoff, so the silence marks the turn.
- **Performance through punctuation.** No SSML breaks (stage 5), so:
  - a full stop is a beat; a new sentence is a breath;
  - put the word you want stressed **last** in its sentence ("The episode goes out at *six*.");
  - one short sentence after two longer ones lands as emphasis. Use it once per cut, at the turn or the payoff;
  - at most one delivery tag per cut (stage 5), and only where the feeling changes, for example `[tired]` on the annoyance.
- **Read it aloud at speed** before generating. If you stumble or run out of breath, rewrite the line.

#### 2a-6. Lines that sound spoken

- One idea per sentence. Most sentences are under 12 words. Vary the length the way talk does.
- Contractions: "it's", "you'd", "doesn't".
- Concrete nouns from the scene: the wardrobe, the café, the ironing board, "minute fourteen". Never "your content", "your audio journey" or "your workflow".
- Numbers said the way people say them: "eleven forty", "about an hour". Readings the app reports (tempo, loudness, key) never go in a voice line or caption; that is the evergreen rule.
- Name what is on screen, not where it is: "it lists every 'um' first", not "as you can see here".
- Write the narration to work with your eyes closed. Then check it with the sound off: do the on-screen words alone still tell the story?
- **Never invent experience.** Opinions and emphasis can be written for the voice. Anecdotes, results and quotes cannot. Write `[NEED: …]` and ask the owner.

#### 2a-7. Banned phrases

C1 checks the evergreen rules. C3 (stage 7) checks the voice: run it with C1 on the script, the ledger and the `.srt` before stage 3. These are banned in the asset's words; this SOP names them only to ban them.

Words: seamless, seamlessly, leverage, unlock, unleash, supercharge, elevate, empower, streamline, game-changer, game changer, revolutionary, cutting-edge, next-level, AI-powered, workflow, solution, journey, landscape, delve, robust, effortless, magic, magically, "in just a few clicks", "we're excited".

Shapes (banned even with clean words):

- the contrast reveal: "It's not X, it's Y", "Not X. Y.", "more than just"
- the negation list: "No X. No Y. Just Z."
- a question that answers itself: "The result?", "The best part?", "Why does this matter?"
- the colon reveal: "Here's the secret: …", "One word: …"
- the fragment drumbeat: "Simple. Fast. Done." (one deliberate fragment per cut at most)
- the tidy closer: "Because your time matters.", "The future of editing is here."
- wisdom-shaped lines nobody could disagree with: "Great tools get out of the way."
- sincerity announcements: "Let me be honest", "Real talk", "Honestly?"
- openers: "Have you ever…", "Imagine…", "In today's…", "Hey guys", "In this video…"
- empty intensifiers: truly, incredibly, literally, simply, actually
- em dashes in on-screen text and captions

C3 catches the words and the shapes a pattern can find; the reader catches the rest (rubric S11).

#### 2a-8. Self-check rubric

Answer each with yes or no, and write the answers into the PR body under stage 2. Any "no" sends the script back.

| # | Check | How to check it |
|---|---|---|
| S1 | Three angles drafted, one picked with a reason | three lines and one reason in `brief.md` |
| S2 | One person with one specific detail | name the person and the detail in one line |
| S3 | Each beat joins the next with but, so or until | write the joining word between each pair of rows in `script.md`; no "and then" |
| S4 | The annoyance is specific | it names a thing, a place or a time; it is not "editing is hard" |
| S5 | Words on screen by 0.5 s; the app by 3 s | stills at 0.5 s and 3 s (Q7) |
| S6 | The hook's promise is kept inside the cut | point to the shot that delivers it |
| S7 | The payoff is heard or seen, not said | the payoff row's footage is app playback or app UI; its voice cell is empty or adds something new |
| S8 | No voice line describes its own picture | read the voice column alone; no "as you can see", no caption read aloud |
| S9 | Voice fits 2.4 words a second, ends 0.3 s before app sound | the stage 2 count per row; `speech_end` in the take notes |
| S10 | One sound cue marks the turn | named in the sound column of the turn row |
| S11 | C1 and C3 print nothing (or each hit has a ledger reason), and no banned shape is left | run both; read the voice column for the shapes in 2a-7 |
| S12 | Every claim has a `claims.md` row naming its source | count voice and caption claims against rows |
| S13 | Nothing invented: no quote, user, number or result not in the ledger | every number and person traces to the ledger or is the reader's own scene |
| S14 | One limit at most, said warmly; one thing to do at most | count them |
| S15 | Read aloud at speed with no stumble | the reader ticks it; a stumble means rewrite |
| S16 | Works muted | the on-screen words alone tell the story (watch the silent render) |

#### 2a-9. Worked example 1: the podcaster, the night before release (30 s, 9:16)

Angles drafted: A1 night before (picked: the clock gives the stakes and the payoff is audible), A3 before/after (kept as the payoff inside A1), A4 things I stopped doing (too list-like for a first cut).
Person: the podcaster with a closet studio. Detail: the guest called in from a café.
Footage: **new story needed.** There is no podcast demo yet. The raw take must be synthetic (a generated two-voice interview with café noise), never a real person (stage 3).

| Time | Beat | Footage | On screen | Voice | Sound |
|---|---|---|---|---|---|
| 0.0-3.0 | Situation | clock on the desk, then the app with a long waveform | 11:40 PM · OUT AT 6 | "Eleven forty. Due at six." | room hum |
| 3.0-8.0 | Annoyance (but) | timeline: hand-scrubbing, a long silence highlighted | MINUTE 14 OF 52 | "The guest chose a café." (3.0-5.7) | from 6.0, 2 s of the raw answer, the grinder audible |
| 8.0-12.5 | Attempt (so) | a hand cut in the timeline; a playhead crosses it | 4× SPEED badge | "Cut by hand, every cut clicks." (8.0-11.2) | the audible splice, once, at 11.5 |
| 12.5-16.0 | Turn (until) | composer, typed at real speed: "Learn the noise from the first two seconds, cut the long pauses, show me the ums before you remove them." | (none) | (none) | tick on send, then 0.4 s near-silence |
| 16.0-25.0 | Payoff | the reply: the filler list shown first; "apply"; steps appear in the chat; play the same answer | IT LISTS THEM FIRST | "It lists every 'um' before cutting." (16.0-19.5), then nothing | from 19.8, **the cleaned answer, app playback** |
| 25.0-30.0 | Sign-off (so) | export dialog, then MP3; end card | edytlab · edit lab | "Your audio stays on your laptop. Go to bed." | room hum out |

Voice: 31 words over 17.4 s of voice window (3.0 + 2.7 + 3.2 + 3.5 + 5.0), so 1.8 words a second; no row is over 1.9, inside even the calm read's 2.2. The grinder is heard, not said.

Claims ledger rows:

| Claim (screen or voice) | Where it is true |
|---|---|
| Noise learned from a chosen stretch | `docs/tools-reference.md`, `noise_reduction`: "the first `noise_duration_sec` seconds of the clip are used as the noise profile", or `noise_from` and `noise_to` for another stretch |
| Long pauses removed | `docs/tools-reference.md`, `truncate_silence`: "Find and remove silent regions in a track" |
| "It lists every 'um' before cutting" | `docs/tools-reference.md`, `remove_fillers`: "Reports by default without changing anything … says what it found and waits" |
| The "um" removal needs a transcript made on the computer, after a one-time download | `docs/tools-reference.md`, `transcribe`: "on this computer. It needs the speech model the user downloads once in Settings → Account" |
| Steps shown and undoable | `docs/tools-reference.md` intro: "Every edit is non-destructive and reversible"; `revert_to`: "Nothing is deleted" |
| Export to MP3 | `docs/tools-reference.md`, `render_final`: "mp3 for compatibility" |
| "Your audio stays on your laptop" | `README.md` "Key features", Local-first: "Audio never leaves your machine unless you export" |
| (Optional cut-down) the level podcast apps expect | `docs/tools-reference.md`, `normalize_loudness`: "-16 for Apple Podcasts". Do not say the number (C1) |
| 11:40, 6 am, minute 14 of 52, the café | the reader's scene, not a product claim. Say so in the ledger |

Accuracy notes: do not call the filler removal accurate or tested on real shows; it was run end to end on one recording (`marketing/README.md`, accuracy rules). The transcript's words reach the AI provider as text, and stay local with Ollama. If transcription is shown, put that in the post copy, not the cut.

#### 2a-10. Worked example 2: the bedroom DJ, two tracks at different tempos (30 s, 9:16)

Angles drafted: A5 wrong first, then fixed (picked: the sagging pitch is an annoyance you can hear, and the fix is the product's point), A2 "how did you do that?" (needs a second voice we would have to invent), A8 timelapse (good for LinkedIn 16:9 later).
Person: the bedroom DJ. Detail: laptop on the ironing board, headphones with one dead ear cup.
Footage: the existing demo story `8-demo-dj-beatmatched-transition` in `apps/desktop/e2e-native/stories/demos.mjs` (Neon Rush and Midnight Drive, synthetic fixtures from `fixtures.mjs`), plus one new shot of the wrong first attempt made with the app's `change_speed`. The fixtures have no vocal, so the attempt is heard as the whole track dropping in pitch.

| Time | Beat | Footage | On screen | Voice | Sound |
|---|---|---|---|---|---|
| 0.0-3.0 | Situation | the app with two tracks loaded; prompt "What am I working with?" | TWO TRACKS. TWO TEMPOS. | "They don't share a tempo." | Midnight Drive, ducked under the voice |
| 3.0-7.5 | Annoyance (so) | both tracks played together, unmatched | (none) | "Played together, the drums clash." (3.0-5.7) | from 6.0, the clash, 1.5 s, app playback |
| 7.5-12.5 | Attempt (but) | Neon Rush slowed with `change_speed`; play | WRONG WAY | "Slow one down. Its pitch sags." (7.5-10.7) | from 11.0, the sagging track, 1.5 s |
| 12.5-16.0 | Turn (until) | undo; composer at real speed: "Bring Neon Rush to Midnight Drive's tempo, keep its pitch, start it under the last 8 bars." | KEEP ITS PITCH | (none) | tick on send, 0.4 s near-silence |
| 16.0-25.5 | Payoff | the steps appear: stretch, move, low-pass and fade on the outgoing track; play the blend | REAL APP · REAL CLAUDE | "Same pitch, last eight bars." (16.0-19.0), then nothing | from 19.3, **the blend, app playback, never sped up** |
| 25.5-30.0 | Sign-off | end card | edytlab · edit lab | "For prep, not live sets. You stay the DJ." | blend tail, ducked |

Voice: 30 words over 16.4 s of voice window (3.0 + 2.7 + 3.2 + 3.0 + 4.5), so 1.8 words a second; no row is over 2.0, inside even the calm read's 2.2. The on-screen words are not read aloud.

Claims ledger rows:

| Claim (screen or voice) | Where it is true |
|---|---|
| The two tracks are synthetic fixtures with different tempos | `apps/desktop/e2e-native/fixtures.mjs` (`midnightDrive`, `neonRush`: "original tracks for the DJ demos"); `README.md` "Demo videos" (Neon Rush matched to Midnight Drive's tempo). The fixture tempos are stable and may be named only with a ledger reason (C1) |
| Asking what you are working with | `docs/tools-reference.md`, `analyze_track` (returns BPM, read-only). Never repeat the reading in a caption (evergreen) |
| Slowing down moves the pitch (the wrong way) | `docs/tools-reference.md`, `change_speed`: "change playback speed without pitch preservation"; `time_stretch`: "Use `change_speed` when the pitch should move with the speed" |
| Brought to the other's tempo, keeping its pitch | `docs/tools-reference.md`, `time_stretch`: "Stretch or compress a track in time, keeping its pitch"; `README.md` "Demo videos" |
| Starts under the last 8 bars | `README.md` "Demo videos": "started under Midnight Drive's last 8 bars"; `docs/tools-reference.md`, `time_shift` |
| Outgoing track fades under a low-pass | `README.md` "Demo videos"; `docs/tools-reference.md`, `low_pass_filter`, `fade`, `crossfade` |
| Undo the wrong attempt | `docs/tools-reference.md`, `revert_to`, and its intro ("Every edit is non-destructive and reversible") |
| "For prep, not live sets" | `marketing/README.md` accuracy rules ("It edits files. Live decks and controllers are on the post-v1 roadmap"); `README.md` "Roadmap" |
| Ironing board, dead ear cup | the reader's scene, not a product claim |

Accuracy notes: the prompt gives the bar count, so the reply does not recite a tempo (`marketing/README.md`, "When you write the prompts for a recording"). Anything the model reports on screen is the take; never repeat it in a caption.

#### 2a sources

These rules are written in our own words; nothing is quoted. They draw on these MIT-licensed skills, with credit to their authors:

- vargHQ, `video-script` (© 2026 vargai Inc., MIT): but/therefore beats, show it and say only what the picture can't, the drift-to defaults, word budgets. <https://github.com/vargHQ/skills/blob/75f4575491fefad0afcc718e1d042ea3c2af160c/video-script/SKILL.md>
- Corey Haines, `copywriting/references/ai-tells.md` (© 2025 Corey Haines, MIT): structural tells, second-generation tells, never inventing experience. <https://github.com/coreyhaines31/marketingskills/blob/90606af73c0848bc7d86e011a2e305c83961e0b3/skills/copywriting/references/ai-tells.md>
- Samuel Berthe, `technical-video-script` (© 2026 Samuel Berthe, MIT): no "as you can see", don't read on-screen text aloud, the script is the audio for an AI voice. <https://github.com/samber/developer-relations-skills/blob/2b1c9c90204bf3feafff44060962861984aa8a9a/skills/technical-video-script/SKILL.md>
- Frank Heijdenrijk, `hook-writer` (© 2026, MIT): hooks taken from the material, each with its failure mode. <https://github.com/social-media-skills/skills/blob/f28cef2b7067ec64e79c9d85421c022c06659e03/skills/hook-writer/SKILL.md>
- Leonxlnx, `taste-skill` (© 2026 Leonxlnx, MIT): the join test, adapted. <https://github.com/Leonxlnx/taste-skill/blob/bada7b70eb0c0f0d59ebfeac5c3022d54646b0eb/skills/taste-skill/references/story.md>
- Tartiner Labs, `video` (© 2026 Tartiner Labs, MIT): effect before cause. <https://github.com/tartinerlabs/skills/blob/727b66921bd6653304dcaf3d3e0d3b84cb6bdc52/plugins/design/skills/video/rules/story.md>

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
| Q9 | Evergreen and voice (C1, C3) | both print nothing for the script, ledger, `.srt` and on-screen text |
| Q10 | Claims | every line of the `.srt` and every voice line maps to a `claims.md` row |
| Q11 | Footage health | dup + drop under 1 % (stage 3); version masked in every take |
| Q12 | Secrets | `grep -rn "sk-ant-\|sk_" marketing/studio <run>` finds nothing new |
| Q13 | Looked at | a contact sheet of at least 16 frames per file, every frame inspected |
| Q14 | Listened to | the owner's sign-off in the PR (the agent cannot listen) |

```bash
# C1: evergreen check (run on text files: script, ledger, .srt, the edit's word lists)
grep -nEi "\bv?[0-9]+\.[0-9]+\.[0-9]+\b|\b[0-9]+ (tools|commands|crates|providers|models|languages)\b|claude-[a-z0-9-]+|\b(opus|sonnet|haiku|fable)\b|\b-?[0-9.]+ ?(lufs|dbtp|bpm|hz|khz)\b|\b[A-G](#|b)? ?(major|minor)\b|unsigned" <files>
# C3: voice check, the banned words and shapes of stage 2a-7 (run with C1, on the same files)
grep -nEi "seamless|leverag|unlock|unleash|supercharg|elevat|empower|streamlin|game.?changer|revolution|cutting.edge|next.level|ai.powered|workflow|\bsolution|journey|landscape|delve|robust|effortless|magic|few clicks|excited|not just|more than just|it's not .*, it's|the (result|best part|catch)\?|here's the (secret|thing)|let me be honest|real talk|honestly\?|have you ever|imagine|in today's|hey guys|in this video|\b(truly|incredibly|literally|simply|actually)\b|—" <files>
# C2: loudness of the final file
ffmpeg -nostats -i <final.mp4> -af ebur128=peak=true -f null - 2>&1 | grep -A12 Summary | grep -E "I:|Peak:"
# Q1/Q2
ffprobe -v error -show_entries stream=codec_name,profile,pix_fmt,width,height,r_frame_rate,sample_rate,channels -show_entries format=duration -of compact <final.mp4>
# Q13: a 16-frame contact sheet (the studio's tools/sheet.py once it exists; reels/tools/sheet.py reads only the demo videos)
ffmpeg -v error -i <final.mp4> -vf "fps=16/<seconds>,scale=480:-1,tile=4x4" -frames:v 1 <final>-contact.png
# Q7: stills at the hook times
for t in 0.5 3; do ffmpeg -v error -ss $t -i <final.mp4> -frames:v 1 <final>-$t.png; done
```

A C1 hit is allowed only where the ledger says why (a fixture's own tempo, "synthetic 124 BPM loop", is stable). So is a C3 hit, for example a fixture file name that contains one of the words.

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
- [ ] 2 script + claims.md; C1 and C3 clean
- [ ] 2a three angles, one picked; spine; S1-S16 all yes
- [ ] 3 footage: story passed, dup+drop <1 %, version masked, cost saved, no key on disk
- [ ] 4 stills looked at; safe zone passed; silent renders
- [ ] 5 narration (or "no voice"): takes fit, usage noted
- [ ] 6 mix
- [ ] 7 Q1-Q13 with numbers; Q14 requested
- [ ] 8 site copy + tests + build; social copy
- [ ] 9 old files moved to archive/, READMEs updated
```
