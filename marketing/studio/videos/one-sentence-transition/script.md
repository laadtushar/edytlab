# Script: one sentence, one DJ transition

SOP stage 2. 9:16, 30 s. Angle 1 from the approved `brief.md`: before and after, sound first. Every word on screen and in the voice has a row in `claims.md` ("Script lines").

**Voice.** The approved brief has no voice, so the cut is made to work with the sound off and with no narration. The Voice column is the optional track for when the owner picks the series voice (SOP "Who decides"). If it is used, it is read as written, "edytlab" is said "edit lab", and no line runs over the app's own playback.

**Footage.** One take of the new story the brief proposes, `8-demo-dj-one-sentence`: the two fixture tracks, Midnight Drive and Neon Rush, one request, then the Listen. The draft on branch `claude/feature/one-prompt-demo-story` (`8-demo-dj-one-prompt-transition`) has the request and the Listen but not the first shot: it needs a "before" Listen of both tracks from the top, as `8-demo-dj-beatmatched-transition` already plays. The take is used only if its Listen passes the one-tempo check in the brief (claims rows 5 and 14). Times are the finished cut's: typing and the wait for the reply play faster with a badge, and both Listens play at real speed.

## Story (SOP 2a)

- **Angles drafted:** five in `brief.md`; the owner approved angle 1, before and after, because the problem is heard in the first second.
- **Person:** the bedroom DJ (SOP 2a-2). **Detail:** the laptop sits on the ironing board.
- **The joins:** the two tracks clash, **so** they won't line up, **until** one sentence goes in, **so** each step shows in the chat, **so** you hear the blend, **but** the set is still yours.

| Time | Beat | Footage | On screen | Voice | Sound |
|---|---|---|---|---|---|
| 0.0-3.0 | Situation | The two lanes, Midnight Drive above Neon Rush, played together from the top, neither one stretched (the story's "before" Listen) | **120 BPM AND 128 BPM** / **PLAYED TOGETHER** | (none) | the clash, app playback at real speed, 0.0-2.6; hard drop to near-silence at 2.7 |
| 3.0-8.0 | Annoyance (so) | The same two lanes, stopped; the camera eases onto Neon Rush's waveform | **ONE OF THEM RUNS FASTER** | "Laptop on the ironing board. These two won't line up." | room tone only |
| 8.0-12.5 | Turn (until) | The chat box; the request typed in full, sped up | **N× SPEED** (the factor from the take's pace marks) | (none) | key ticks, low; `tick` from `sfx.py` on send, then 0.4 s near-silence |
| 12.5-18.5 | Payoff, the steps (so) | The reply; the camera follows each tool chip as it appears, sped up | **REAL APP · REAL CLAUDE** / **N× SPEED** | "It slows the faster one to match and keeps its pitch." (12.5-15.5) | one soft tick per chip, low; silent from 18.2 |
| 18.5-26.0 | Payoff, heard (so) | The two lanes; playback of the transition from 0:12, real speed, Neon Rush coming in under Midnight Drive | **LISTEN** | (none) | the app's playback only, nothing over it |
| 26.0-30.0 | Sign-off (but) | The end line over the last frame of the lanes (26.0-27.5), then the end card with edytlab.com alone | **YOU STAY THE DJ.** / **edytlab.com** | "Edit lab does the prep. The set's still yours." (26.3-29.5) | the blend's tail, ducked under the voice, out by 30.0 |

## Checks this script meets (SOP stage 2)

- On screen: two lines at most a title; the longest line is "ONE OF THEM RUNS FASTER" (23 characters); the busiest beat is the first, 34 characters in 3 s.
- Voice: 30 words over the three voiced beats (10 in 5 s, 11 in 6 s, 9 in 4 s), so 2.0 a second overall and at most 2.25 in any beat; the steps line ends 3 s before the Listen, and the sign-off starts after it.
- The first words are on screen by 0.5 s and the app is on screen from the first frame.
- Nothing on screen or in the voice repeats what a detector or the model reported. The two tempos are the fixtures' own (claims row 2), not a reading.
- The fixtures have no vocals, so no line speaks of a voice or a vocal.
- `check_script.py` output is in the PR that adds this file.
