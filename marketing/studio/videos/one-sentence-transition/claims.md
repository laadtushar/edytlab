# Claims: one sentence, one DJ transition

Every claim the brief implies, where it is true, and how sure. Checked 2026-12-20 on `origin/main` at `2bd85e0d` (the release commit, "chore(release): v0.10.0 (#1115)").

[Certain] = checked in code, a test or a command I ran. [Likely] = follows from code or docs I read, not run end to end. [Guessing] = not checked.

## Claims in the media

| # | Claim (as it would appear) | Where it is true | Confidence |
|---|---|---|---|
| 1 | One sentence makes the whole transition (stretch, place, crossfade, low-pass) | **Not shown by any footage today.** `stories/demos.mjs` `8-demo-dj-beatmatched-transition` uses six requests. A single request has room: the per-request budget is 20 tool calls (`MAX_TOOL_CALLS_PER_TURN = 20`, `crates/ai/src/prompt.rs:33`) and the job needs about five to seven (two analyses, `time_stretch`, `time_shift` or `move_clip`, two `fade`s, `low_pass_filter`). The claim becomes true only when the new story `8-demo-dj-one-sentence` passes with its assertions. | [Guessing] until that story passes |
| 2 | The two tracks are at 120 and 128 BPM | Fixture facts: `apps/desktop/e2e-native/fixtures.mjs:133,135` (`midnight-drive-120bpm.wav`, `song({ bpm: 120 })`; `neon-rush-128bpm.wav`, `song({ bpm: 128 })`). A fixture's own tempo is stable and allowed (SOP stage 7, C1 note). | [Certain] |
| 3 | The incoming track is time-stretched to the other's tempo, keeping its pitch | `time_stretch` in `docs/tools-reference.md`; the existing story asserts the new length equals the old times 128/120 within 0.4 s (`stories/demos.mjs`, step 2) | [Certain] for the tool; [Likely] for the new story until it runs |
| 4 | The blend is a crossfade with a low-pass on the outgoing track | `fade`, `low_pass_filter` in `docs/tools-reference.md`; the existing story asserts the low-pass (`lowPassed(ctx, 0, blend)`) | [Certain] for the tools |
| 5 | What you hear is the blend at one tempo | **Known problem**: in the existing take, live playback of the transition plays one track unstretched (under diagnosis; no issue number found). Playback plays the rendered preview mix (`freshMix` presses `render-preview-button`, `stories/demos.mjs:158`). True only for a take whose Listen passes the one-tempo check in the brief. | **Fails today** |
| 6 | "real app · real Claude" | True only if recorded through `claude-proxy.mjs` with the real model (`marketing/README.md`, never `fake-llm.mjs`) | rule for stage 3 |
| 7 | "You stay the DJ" (end line) | `brand-voice.md` "Before and after" uses it; the editor edits files and is not for live performance (`marketing/README.md`, accuracy rules) | [Certain] |
| 8 | Before/after shot: "both tracks played together" is the raw fixtures | The existing story films it as its first Listen ("Before: both tracks from the top, at different tempos") | [Certain] for the story step |
| 9 | "One sentence": the take holds exactly one request | The take: the story sends one request and has no correction step (the draft `8-demo-dj-one-prompt-transition` on branch `claude/feature/one-prompt-demo-story` is written that way: "a second request would break the video's one claim"). `step()` in `stories/demos.mjs` answers "yes" once when Claude asks before acting and writes the note "Claude asked before acting; answered yes" to the take; a take with that note is not used, because the second message breaks the claim. | rule for stage 3 |
| 10 | The request on screen | It is the text the story types, character for character; the cut shows it as typed and adds no caption of it | rule for stage 4 |
| 11 | Neon Rush comes in at 16 s and its pitch is kept | The take's assertions in the draft story: the heard length of Neon Rush is its old length times 128/120 within 0.4 s (`time_stretch`, "keeping its pitch", `docs/tools-reference.md`), and it is heard from 16 s within 0.1 s | [Likely] until the take passes |
| 12 | "N× speed" badges | The story's pace marks (`ctx.pace`, `apps/desktop/e2e-native/stories/demos.mjs`: `HANDS = 1.25`, `LISTEN = 1`); `make-demo-videos.mjs` turns them into segments with their speed. SOP stage 4 badges every sped-up stretch with its factor | [Certain] for the marks |
| 13 | "Listen": the app's own playback at real speed | `listen()` in `stories/demos.mjs` sets `ctx.pace(LISTEN)` (`LISTEN = 1`) for the playback and presses the app's own play button on a fresh preview mix; the cut does not edit or speed it | [Certain] |
| 14 | The Listen is heard at one tempo | Row 5: true only for a take whose Listen passes the one-tempo check in `brief.md` (owner decision 2a). No caption or voice line says "one tempo"; the picture and the sound carry it | **fails today** (row 5) |
| 15 | "edytlab.com" on the end card | The site's address: `README.md` ("Website: <https://edytlab.com>") | [Certain] |

## Claims the brief must not make

- No detected tempo, key or loudness on screen (evergreen rules). The 120/128 are the fixtures' own, not what `analyze_track` reports.
- No "automatic" or "AI picks the transition": the DJ's sentence carries the numbers.
- No model name; no version; not "for live DJing".
- No caption or voice line names the fades or their shape: the request asks for them and they are heard in the Listen, but the story does not assert them.

## Release gate (evidence, not media: C1 hits in this section are expected)

| Check | Result |
|---|---|
| The tools in this video shipped before v0.10.0 | `time_stretch`, `fade`, `low_pass_filter` and `time_shift` are in v0.9.5 and earlier (the changelog's v0.9.5 entry, "115 tools", and `marketing/README.md` safe-claims table). Nothing here depends on a v0.10.0 feature. [Certain] |
| The release that is filmed | v0.10.0 was **not yet Latest** at 22:40 UTC on 2026-12-20: `gh api repos/laadtushar/edytlab/releases/latest` named `v0.9.5`, and `v0.10.0` was a draft with 6 assets. Film only from a published release that contains the tempo-clash fix, if the fix is in the app. |

## Failed or unshipped

- Claim 1 has no footage: a new story is needed.
- Claim 5 fails on the existing take: the Listen plays two tempos.
- Research file idea #1 names the story `8-demo-beatmatched-transition`; its real id is `8-demo-dj-beatmatched-transition` (`stories/demos.mjs:263`).

## Script lines

Every word on screen and in the voice of `script.md`, and the row that makes it true.

| Line (screen or voice) | Where it is true |
|---|---|
| "120 BPM AND 128 BPM" / "PLAYED TOGETHER" (on screen) | Row 2: the fixtures' own tempos, 120 BPM and 128 BPM (`apps/desktop/e2e-native/fixtures.mjs`, `song({ bpm: 120 })` and `song({ bpm: 128 })`), stable, so allowed with this reason (SOP stage 7, C1 note). Row 8: both tracks played from the top, unstretched |
| "ONE OF THEM RUNS FASTER" (on screen) | Row 2: Neon Rush is 128 and Midnight Drive is 120 |
| "Laptop on the ironing board." (voice) | The reader's scene: the bedroom DJ's detail from SOP 2a-2. Not a product claim |
| "These two won't line up." (voice) | Row 2 (two tempos) and row 8 (the clash heard in the first shot) |
| "N× SPEED" (on screen) | Row 12 |
| "REAL APP · REAL CLAUDE" (on screen) | Row 6 |
| "It slows the faster one to match and keeps its pitch." (voice) | Rows 3 and 11: Neon Rush, the faster track, is stretched to Midnight Drive's tempo keeping its pitch |
| "LISTEN" (on screen) | Row 13 |
| "YOU STAY THE DJ." (on screen) | Row 7 |
| "Edit lab does the prep. The set's still yours." (voice) | Row 7, and `marketing/README.md` accuracy rules: "It edits files. Live decks and controllers are on the post-v1 roadmap", so the claim is prep, not playing live. "Edit lab" is how "edytlab" is said (SOP 2a-9 end card, "edytlab · edit lab") |
| "edytlab.com" (on screen) | Row 15 |
