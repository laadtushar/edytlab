# Brief: one sentence, one DJ transition

SOP stage 1. Written 2026-12-20. Approved by the owner on 2026-12-21, with the recommended angle and answers below.

| Field | Value |
|---|---|
| Idea | **#1** in `marketing/video-research-2026.md` section 6, "One prompt, one transition" |
| Slug | `one-sentence-transition` |
| The one message | You type one sentence, and two tracks at different tempos come out as one blended transition you can hear. |
| Pillar (`brand-voice.md`) | 1, "Say it, it happens" |
| Audience | DJs who prep sets on a laptop: bedroom and club DJs who know what beatmatching is and find the prep slow. Not people looking for a live-performance tool. |
| Voice | **No voice** (recommended). The app's own playback is the sound worth hearing, and words on screen carry the rest. A voice is optional later; it would need the series voice the owner picks (SOP "Who decides"). |
| Call to action | One: the download link, `https://github.com/laadtushar/edytlab/releases/latest`, in the post text. The end card says `edytlab.com` and nothing else. The post text, not the video, says the installers are unsigned (`marketing/README.md`: say it wherever a download link appears; evergreen rules keep it out of the media). |

## Platforms

Frames and lengths from research file section 7.

| Platform | Frame | Length of this cut | Platform maximum |
|---|---|---|---|
| Instagram Reels | 9:16, 1080x1920 | 20-30 s | 3 min (over 3 min is not recommended to new audiences) |
| YouTube Shorts | 9:16, 1080x1920 | 20-30 s | 3 min |
| TikTok | 9:16, 1080x1920 | 20-30 s | organic limit unverified; ads allow 10 min |

One master, three uploads. No 16:9 or 1:1 cut in this brief.

## Hook

**Plain hook (research file):** "One sentence. One DJ transition."

## Angles

Each is a hook and a one-line outline, not a script. All of them use the same footage (below) and pass `claims.md`.

| Rank | Angle | First second | Outline | Why this rank |
|---|---|---|---|---|
| **1 (recommended)** | **Before/after, sound first** | The two fixture tracks playing on top of each other, out of time. Words: "120 BPM and 128 BPM. Played together." | Clash for 2 s, cut to the sentence being typed, the tool chips appear, then the same moment again, blended. End: "You stay the DJ." | The problem is audible in the first second, before anyone reads. Sound-on platforms reward that. The end line answers the "is this the end of DJing?" worry in the Ableton thread below. The tempos are the fixtures' own, which the evergreen rules allow. |
| 2 | Plain | "One sentence. One DJ transition." over the empty chat box | Type, chips, listen. | Clear and safe. Weaker first second: nothing to hear until the end. |
| 3 | Contrarian | "It doesn't pick the transition. You do." | The sentence names the start point and the fade length, then you hear exactly that. | Sets it apart from auto-mix apps without naming one. Needs the sentence to carry the DJ's own numbers, which the evergreen prompt rule already asks for. |
| 4 | Challenge | "One sentence. Hands off the timeline." | The pointer stays off the timeline for the whole take; a corner label says so. | Fun, but the story must then never touch the timeline, and a viewer cannot check that from a 9:16 crop. |
| 5 | Dry humour, a scene | "The night before a gig: counting bars." | A beat of the DJ counting, then: "Or type this." | The scene is the reader's own, as `brand-voice.md` wants. It spends two seconds before the product shows, against the 3 s rule (SOP stage 4). |

**Hook variant drawn from the references:** "120 and 128. One sentence later:" (the before/after pattern of the Figma reel and of DJ tutorial shorts that open on the tempo gap).

**First-person options (owner's call, never written as fact):** "I got tired of counting bars, so I made an editor I can just tell." or "I built this for my own set prep." The owner says or approves one, or there is none.

## Footage

| Shot | Source | Status |
|---|---|---|
| The clash: both fixture tracks from the top, unstretched | The existing story already films this ("Before: both tracks from the top, at different tempos", `stories/demos.mjs`) | **new story** (the existing take is 15 fps at scale 1, which the SOP does not accept: `ffprobe` gives 1280x776, 15/1 for `website/public/demos/dj-beatmatched-transition.mp4`) |
| One sentence typed into the chat, the reply and its tool chips | No story sends one sentence today: `8-demo-dj-beatmatched-transition` takes six numbered requests (tempo question, stretch, place, blend, master, export), plus one correction when the placement is off | **new story** `8-demo-dj-one-sentence` (proposed): the same two fixtures, one request, assertions as the existing story has (stretched to 120, placed at 16 s, fades and low-pass present) |
| The blended transition, heard | The Listen step after the edit | **new story**, with the condition below |
| End card | Remotion, the brand tokens from `promo-v0.7.0/remotion/src` | have (once `marketing/studio/` exists) |

**The tempo clash in the existing take.** In the existing take, live playback of the transition plays one track unstretched, so the Listen has two tempos at once. This is under diagnosis (no issue found by a search of the repo's issues on 2026-12-20). So the footage needs **one of**:

1. **A new take on the released app whose transition Listen measures clean at one tempo** (recommended). The check, run on the take's own audio before it is used: cut the Listen window from the recording, then run onset or beat tracking over 4-second windows across the overlap. It passes when every window shows one beat period (120 BPM, the fixture's tempo) and none shows a second period at 128. The reading is QC only and never goes on screen (evergreen rule). If the clash is in the app, a new take reproduces it, so this option waits for the fix, and the fix has to be in the build that is filmed.
2. **A cut that uses only the mastered export's Listen.** In the existing story the last Listen comes after mastering, when the session holds the mix-down the agent made to compress it (`marketing/README.md`, master bus notes). That Listen must pass the same check; it is not assumed clean. This option needs a new take of the six-request story at scale 2 and 30 fps, and then **the hook cannot say "one sentence"**: angle 1 becomes "Six requests. One transition." or the brief changes.

The sentence for the new story is the story author's at stage 3, following the evergreen prompt rules (give the numbers, one job). A draft for the owner to judge the idea by: *"Match Neon Rush to Midnight Drive's tempo without changing its pitch, start it at 16 seconds, and crossfade the two over the last 16 seconds with a low-pass on Midnight Drive as it fades."*

Recording rules (SOP stage 3): the released app built from the release tag, scale 2, 30 fps or better, the real model through `claude-proxy.mjs` with a `BUDGET_USD`, the status bar's version under the `MASK` box, every app shot labelled "real app · real Claude", the typing and the wait sped up with an "N× speed" badge, the Listen at real speed.

## References

How others show this, and what this brief takes from each. Status: **read** means opened today; **snippet** means seen only as a search result.

| Reference | Pattern | Takeaway | Status |
|---|---|---|---|
| r/beatmakers, "Claude AI can control Ableton through MCP (is this the end?)", <https://www.reddit.com/r/beatmakers/comments/1s48gpm/> | A two-prompt synthwave demo, and a title that is a worry | Musicians meet these demos with fear for the craft; end on "You stay the DJ" | snippet |
| Club Ready DJ School, "How to Mix Tracks 20 BPM Apart", <https://www.tiktok.com/@clubready.djschool/video/7715061834642312469> | Names the exact tempo gap in the title | Open on the numbers a DJ recognises: 120 and 128 | snippet (title only) |
| Instagram reel "From 100 BPM to 128 BPM!", <https://www.instagram.com/reel/DfXf-mCRNS6/> | Before/after of a tempo jump, "part two" series | The gap itself is the hook; a series format fits idea #12 later | snippet |
| Figma Weave reel "Weave tools, now via MCP", <https://www.instagram.com/reel/Db5wP5qAMS5/> | Three arrow steps: connect, ask, get it back | Three beats are enough: clash, sentence, blend | read (caption; 106,009 plays, 2026-08-11) |
| r/foss, "I spent 5 months building a music player because I wanted karaoke lyrics for my FLAC files. That's it.", <https://reddit.com/comments/1vbuzzz> (440 points) | One plain, specific reason; admits the alternatives exist | If a founder line is used, make it one small true reason, not a mission | read (post text) |

## Remotion pieces

The studio is seeded from `promo-v0.7.0/remotion` (Remotion 4.0.534). Useful, and what each would cost:

- **TikTok template** (<https://www.remotion.dev/templates/tiktok>): word-by-word captions. We already have `.srt` timing; take the caption style only. No Whisper needed.
- **Elements, "Popping Word Captions"** (<https://www.remotion.dev/elements/captions/popping-word-captions/>): same use. `npx remotion elements use` needs Remotion 4.0.542 or later (<https://www.remotion.dev/docs/cli/elements/use.md>), so installing it this way means a Remotion upgrade, which the SOP puts behind the owner's licence confirmation. Recommendation: copy the idea by hand, no upgrade.
- Not used: "Mirrored Spectrum". The app's own waveform is on screen and is real; a drawn spectrum adds nothing true.

## Owner decisions

1. **Approve the brief and pick an angle.** Recommended: angle 1, before/after with the clash first.
2. **Footage path for the tempo clash.** (a) Wait for the playback fix, then take the one-sentence story on a release that has it, and use it only if its Listen passes the one-tempo check; (b) film the six-request story and cut only the mastered Listen, and drop "one sentence" from the hook. Recommended: (a). The hook is the whole point of this video, and (b) changes the message.
3. **A new story `8-demo-dj-one-sentence`** with a `BUDGET_USD` cap (real model spend). Recommended: yes, with the same assertions the six-request story has.
4. **Voice.** Recommended: none.
5. **A first-person line.** Options above, or none. Recommended: none in the video; the owner's line, if any, goes in the post text.
