# Takes: edit an audio project from Claude Code

SOP stages 3 and 5. Filmed 2026-12-21 on Linux (Xvfb, openbox) with the v0.10.0 release's `edytlab-mcp`
(`edytlab-mcp-0.10.0-linux-x86_64.tar.gz`) and a v0.10.0 build of the app. Claude Code CLI 2.1.354. No voice.

| Take | File | Run | Frames | Model spend |
|---|---|---|---|---|
| Terminal, dummy | not kept | `apps/desktop/e2e-native/terminal/take.sh` against `fake-anthropic.mjs` | 1920x1080, 30 fps | USD 0 |
| Terminal, interactive | not kept | `STYLE=chat`, real API | refused: "Credit balance too low" on every interactive request, while `claude -p` worked (only requests with the `claude-code-20250219` beta header were refused) | USD 0 |
| **Terminal** | `public/edit-from-claude-code/terminal.mp4` (22.4 s) | `take.sh` (`STYLE=p`), real API. Claude Code called `list_session`, then `fade` (track 0, in, 0-1 s), then replied | 1920x1080, 30 fps, checked on stills | 58,481 cache-write, 116,425 cache-read, 6 input and 293 output tokens: about USD 0.43 [Likely: the tokens are from the session log; the price is Opus 5 list pricing, not checked for this model] |
| **App** | `public/edit-from-claude-code/app.mp4` (25.5 s, with the app's sound) | story `10-mcp-open` on the project the terminal take edited, opened through the GTK folder picker. Passed | 3200x2000 (scale 2), 30 fps, 764 frames, checked on stills: the fade-in is drawn on the waveform, and the mix plays | USD 0 (no model in this half) |

Owner OK: USD 5 cap (2026-12-21 20:27), and filming with `claude -p` (21:23). Spent in all about USD 0.50,
counting the probes that found the interactive refusal.

## The first cut

`out/edit-from-claude-code/edit-from-claude-code-16x9.mp4`, 55.6 s, cut with ffmpeg (the studio has no Remotion
cut yet):

1. Hook card, 3.5 s: "Claude Code can't hear audio." then "It can still edit it." (angle 1).
2. The terminal take at 1x (nothing sped up, so no speed badge).
3. The app take, scaled into the 16:9 frame. The status bar's version is masked, and "real app · real Claude" sits
   in the status bar.
4. End card, 3.5 s: "The edit is done on your computer." and `edytlab.com`.

Not in this cut: the 1:1 reframe, an .srt (it has no spoken words) and the Code Hike title for the command.
