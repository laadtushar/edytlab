# Narration for the DJ demos

**Current (2026-12-20): narrated copies for social use.** Each of the three DJ demos has a narrated twin, `marketing/reels/demo-dj-{beatmatched-transition,extended-club-intro,mini-mix}-narrated.mp4`, made on the recordings that the website plays (rebuilt from the same clips on the 2026-12-21 recordings). Voice: Roger (`CwhRBWXzGAHq8TQ4Fs17`, premade), `eleven_v4`, one take per line through the ElevenLabs MCP connector on the Starter plan (commercial licence; 434 characters). The lines are in [`../../reels/audio/demos/lines.json`](../../reels/audio/demos/lines.json) and the clips in `../../reels/audio/demos/<demo>/<cue>.mp3`. Each mix was built with `../../reels/add-narration.sh ../../website/public/demos/<demo>.mp4 ../../reels/demo-<demo>-cues.json ../../reels/audio/demos/<demo> ../../reels/demo-<demo>-narrated.mp4`.

- Every line fits its cue's `max_seconds`, and on a Listen cue it ends before `voice_end` so the music after that point plays alone.
- No line names a number reading, version, model or provider, and none is in the first person. The old "Done: exported, minus fourteen LUFS" line became "Done. One finished file."
- Loudness -14.2 LUFS integrated on all three; true peak -1.2, -1.3 and -1.4 dBTP. Durations match the plain demos.
- Nobody has listened to them yet. Disclose the AI voice where a platform asks.

**The website's demos stay plain.** `website/public/demos/` carries no voice, and the site never copies a `*-narrated*` file (`docs/agents/website.md`).

**History.** The voice-over for the earlier recordings, with its script, voice tracks, timing and checks, is in [`../../archive/demos-narration/2026-10-26-old-recordings/`](../../archive/README.md): its lines said things the new takes do not (a tempo and key to ask for, BPM numbers, a 1:21 export), and it is ElevenLabs free-plan audio, not for posting. The earlier beatmatch narration is in `../../archive/demos-narration/2026-10-24-f-major-line/`.
