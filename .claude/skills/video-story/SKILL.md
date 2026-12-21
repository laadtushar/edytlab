---
name: video-story
description: Use when writing or revising a script or brief for an edytlab video, reel, demo or launch cut (marketing/studio/videos/<slug>/). Finds the story first, keeps the voice slow and plain, and loops each script through check_script.py and the claim ledger until both are clean.
---

# Writing an edytlab video script

Target: a script that tells one small story (one person, one annoying job, the moment the app ends it), is
read at a pace a listener can follow, says nothing the claim ledger cannot back, and passes the lint.

`marketing/video-sop.md` is the source of truth. This skill points into it and adds only what the SOP
does not say about working through it. Where they disagree, the SOP wins; fix this file.

## Read first

- `marketing/video-sop.md` stage 1 (brief), stage 2 (script and claim ledger) and all of 2a (story):
  the angle menu, the cast, the six-beat spine and its word budget, hooks, sound, spoken lines, banned
  words and shapes, the S1-S16 rubric, and the two worked examples (2a-9, 2a-10). Read 2a whole
  before writing a line; the examples are the shape to copy.
- Stage 7, the C1 (evergreen) and C3 (voice) greps and when a hit is allowed.
- `marketing/brand-voice.md` and `marketing/README.md` "Evergreen media rules" and "The accuracy
  rules": they win over the SOP.
- `marketing/studio/videos/*/brief.md` and `claims.md`: the briefs already written, for format.

## Where files go

One folder per video, `marketing/studio/videos/<slug>/`: `brief.md`, `claims.md`, `script.md`.
Nothing else from this skill goes anywhere else.

## Steps

1. **Brief.** Write `brief.md` per SOP stage 1, with three angles from 2a-1 and one sentence on
   why the pick won. Done when every platform row names an aspect and a maximum length, and the
   owner has approved it in the PR or issue (ask; do not assume approval).
2. **Story before lines.** Pick the person from the 2a-2 cast and their one detail, then lay the
   six beats so each joins the last with *but*, *so* or *until*. Done when you can say the story in
   one sentence and no join is "and then".
3. **Shot table.** Write `script.md` as the SOP's table (Time, Beat, Footage, On screen, Voice,
   Sound). Give every voice line its own window in brackets when it is shorter than the beat, as
   the worked examples do, ending 0.3 s before the app's own sound. Done when every row has a time.
4. **Ledger.** One `claims.md` row per claim on screen or in the voice, naming the file and the words
   that make it true (`docs/tools-reference.md`, `README.md`, a test, the take). Done when every
   on-screen word and voice line maps to a row, and none rests on what a detector reported
   (tempo, key, loudness).
5. **Lint loop.** From the repository root:
   `python3 marketing/studio/scripts/check_script.py marketing/studio/videos/<slug>/script.md`
   Fix every FAIL and rerun. Read each WARN and fix it or say in the ledger why it stays.
   Done when it prints `0 fail`.
6. **Pace by voice window.** The lint divides a row's words by the whole beat, not the bracketed
   voice window, so it can pass a line that is too fast. For each bracketed line, count its words
   and divide by its window. Done when no line is over 2.4 words a second (2.2 for a calm read).
7. **Rubric.** Go through S1-S16 (2a-8) and read every voice line aloud at speed. Done when every
   line is a yes; a stumble means rewrite that line and go back to step 5.

## Voice rules that change what you would write by default

- Spoken forms: "eleven forty", "about an hour", contractions. Never a version, a tool count, a
  model name or a reading the app reports (C1).
- Plain words a listener knows. No audio-engineering or DJ jargon in the voice unless the brief's
  audience uses it daily, and then one term per cut at most.
- Shorter wins: when a line is over the pace, cut words before you stretch the window into the
  app's own sound.
- The voice adds the stake; it never reads the on-screen words aloud.
- The payoff is heard or seen, never said. Stop right after it.
- Never invent a user, quote, result or anecdote. Write `[NEED: …]` and ask the owner; the lint
  fails until it is resolved.
