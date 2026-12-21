# marketing/studio

The one Remotion project every edytlab marketing video is edited in. How a video is made, start to finish, is
[`marketing/video-sop.md`](../video-sop.md); where each video's files go is [`videos/README.md`](videos/README.md).
Seeded from the v0.7.0 promo's Remotion edit (camera, layout, safe-zone check, brand tokens, components) without its
release-specific cuts; that edit was retired from the tree on 2026-12-20 and is in git history (only the promo's first,
scripted version stays, in `marketing/archive/promo-v0.7.0/`). Standalone: outside the pnpm workspace, like `website/`. Remotion is pinned (4.0.534);
re-read its licence before any upgrade. Music from ElevenLabs Music (Starter plan) is cleared for organic posts only, not
paid ads (owner decision; `marketing/assets/MANIFEST.md`, decision 3).

```bash
pnpm install --ignore-workspace
# Remotion downloads its own headless shell on first render; REMOTION_BROWSER_EXECUTABLE overrides it only where that is blocked.
node scripts/stills.ts <Comp> work/stills 0.5 3 <more seconds>   # look at these before any full render
tools/build.sh <Comp>                                             # silent render, cues, .srt into work/
pnpm typecheck && pnpm tokens:check && pnpm test
```

Before stage 3, lint each script (from the repository root; Python 3.10 or later, standard library only):

```bash
python3 marketing/studio/scripts/check_script.py marketing/studio/videos/<slug>/script.md
```

It fails, with `file:line` messages, on a voice line over 2.4 words a second of its beat (`--wps 2.2` for a calm read),
on-screen words over two lines, 42 characters a line or 20 a second, "and then", a C1 (evergreen) or C3 (banned phrase)
hit the video's `claims.md` does not mention, a gap or overlap in the timings, and a `[TK]` or `[NEED: …]` left in. The
full list is in its docstring. It is adapted from vargHQ/skills' `video-script` lint (MIT, © 2026 vargai Inc.; the
licence and the pinned source are in the file's header). Its tests: `python3 -m unittest discover -s scripts -p "test_*.py"`.

Agent sessions: `npx remotion skills add` installs Remotion's skills (`remotion-studio`, `remotion-render`, …) into
`.agents/skills/`, which git ignores: they are Remotion-licensed, so each checkout installs its own. `skills-lock.json`
pins the source and the hashes last reviewed; read a skill before using it, as the installer asks. The skills track
Remotion's latest release and the studio pins 4.0.534, so check a flag they name against `npx remotion render --help`
(4.0.534 has `--public-license-key`, not `--license-key` or `--is-production`). `npx remotion versions` warns that
zod is 4.6.7 rather than 4.5.4: that is the override in `package.json`, kept for a high advisory fixed in 4.6.6 (#836).

| Path | What |
|---|---|
| `src/brand.ts`, `src/tokens.generated.ts` | Colours generated from `website/app/globals.css` (`pnpm tokens`; `pnpm tokens:check` fails on drift or a text colour under 4.5:1), Inter, the honesty notes, the end card's words |
| `src/layout.ts` | 9:16, 16:9 and 1:1 frames with their safe areas (9:16: Meta's 14 % top, 35 % bottom, 6 % sides) |
| `src/components/SafeCheck.tsx` | Measures every added word as the browser lays it out and throws if it leaves the safe area |
| `src/camera.ts`, `components/FootageCam.tsx` | The virtual camera over a scale-2 take, capped at `MAX_SCALE` |
| `components/HonestyNote.tsx`, `components/SpeedBadge.tsx` | "real app · real Claude" on every app shot; "N× speed" on every sped-up stretch |
| `src/timeline.ts`, `src/cuts.ts` | A cut as data (shots, segments, titles, rings, the end card) and the list of cuts |
| `scripts/check_script.py` | The script lint (SOP stage 2): voice pace, on-screen limits, C1, C3, "and then", placeholders |
| `src/examples/TitleCard.tsx` | `TitleCard-9x16` and `TitleCard-16x9`: the pipeline's smoke test, never published |
