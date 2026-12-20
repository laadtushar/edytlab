# videos/

One folder per video, `videos/<slug>/`, made to [`marketing/video-sop.md`](../../video-sop.md):

| File | Stage | What it holds |
|---|---|---|
| `brief.md` | 1 | The idea's number from the research file, the one message, audience, platforms with frame and length, hook line, footage needed, call to action, voice or no voice |
| `script.md` | 2 | The shot table: time, footage source, on-screen words, voice line, sound |
| `claims.md` | 2 | The claim ledger: one row per claim on screen or in the voice, naming where it is true |
| take notes (`takes.md`) | 3, 5 | Each take's run, frame health and cost; the voice id, model, settings and characters used |

The rest of a video lives beside it in the studio:

- Takes (the recorded footage) in `public/<slug>/`, read by the edit with `staticFile('<slug>/<take>.mp4')`.
- The edit in `src/cuts/<slug>.ts`, listed in `src/cuts.ts`.
- Scratch (stills, the bundle, silent renders, cues) in `work/`, which git ignores.
- Finished files in `out/<slug>/`: `<slug>-<aspect>.mp4`, `<slug>-<aspect>.srt`, `<slug>-<aspect>-contact.png` and `picture-only/`. Nothing else in `out/` is committed.
