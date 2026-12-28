# Takes: Apple Lossless opens on Linux

| Take | When | Build | Story | Cost | Result |
|---|---|---|---|---|---|
| 1 | 2026-12-21 17:57 UTC | `main` after #1140 (not v0.10.0) | `apps/desktop/e2e-native/stories/alac.mjs`, id `9-alac-drop`, scale 2, 30 fps | $0 (no model: a drop loads through `batch_load`) | Passed: one track after the drop, the mix played. Kept as `marketing/studio/public/apple-lossless-on-linux/take-1.mp4` (27.5 s) |

The finished cut is `marketing/studio/out/apple-lossless-on-linux/apple-lossless-on-linux-16x9.mp4` (15.1 s, 1920x1080, the app's own sound, silent until Play), cut from take 1. Its `.srt` is the three burned-in lines, timed from the cut's frames: 0.000, 2.033 and 7.767 s.

Because the take is from `main`, the landing screen lists M4A on Linux (#1140), which v0.10.0 does not. The site shows the clip only once a release carrying #1140 is Latest (`docs/agents/website.md`, "Feature clips").
