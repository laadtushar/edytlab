# terminal/

Films a real terminal for videos that show another tool driving edytlab: so far the first half of
`marketing/studio/videos/edit-from-claude-code`, where Claude Code adds `edytlab-mcp` and asks for one edit. The
second half, the project opened in the window, is the story `10-mcp-open` (`../stories/mcp.mjs`).

| File | What it does |
|---|---|
| `take.sh <out.mp4>` | Resets the demo, opens the terminal, films it at 1920x1080, 30 fps (x11grab) while `xdotool` types `claude mcp add ...` and the request, and stops once the session log holds the `fade` call and an `end_turn` |
| `reset.sh` | A fresh `~/Music/vocal-demo` for `$DEMO_USER` (default `dj`) holding `vocal.wav` from `$FIXTURE` and loaded as one track, and a Claude Code home with no MCP server added |
| `term.sh` | The filmed xterm, started with a clean environment |
| `mcp-call.py` | A minimal stdio MCP client for `edytlab-mcp`; `reset.sh` loads the fixture with it |
| `fake-anthropic.mjs` | A scripted Messages API for a free dummy run: it answers with `list_session`, then `fade`, then a reply |

## Running it

Needs an X display (`DISPLAY`, default `:99`, 1920x1080) with a window manager, `xdotool`, `ffmpeg`, `xterm`, Claude
Code and the release's `edytlab-mcp` on `PATH` (or in `TOOL_PATH`, which `term.sh` gives the filmed shell), and a disposable `$DEMO_USER` account: `reset.sh` deletes its Claude Code home (`~/.claude`, `~/.claude.json`) and stops its xterm and edytlab-mcp processes on every take. `FIXTURE` is a wav, e.g. the `voice()`
fixture from `../fixtures.mjs`.

- Dummy run, $0: `node fake-anthropic.mjs &` then
  `ANTHROPIC_BASE_URL=http://127.0.0.1:8787 ANTHROPIC_API_KEY=sk-dummy-0000 FIXTURE=... ./take.sh take.mp4`.
- Real take: `ANTHROPIC_BASE_URL=https://api.anthropic.com ANTHROPIC_API_KEY=<key> FIXTURE=... ./take.sh take.mp4`.
  It spends money: state the expected cost and get the owner's OK first. Read the spend from the session log's
  `usage` (`~$DEMO_USER/.claude/projects/*/*.jsonl`) and write it in the video's `takes.md`.

Then close the terminal (the server holds the project's lock while Claude Code runs it) and film the window:
`MCP_PROJECT=/home/${DEMO_USER:-dj}/Music/vocal-demo ./run-suite.sh 10-mcp-open` with the recording settings in
`docs/agents/website.md`.

## Gotchas

- `STYLE=p` (the default) films `claude -p "..."`. `STYLE=chat` films the interactive session, which shows first-run
  screens the generated home does not pass: onboard once by hand and set `CLAUDE_HOME_TEMPLATE` to a copy of that
  home (`claude.json` and `dotclaude/`).
- `ENABLE_TOOL_SEARCH=false` (in `term.sh`) makes Claude Code offer the edytlab tools up front; otherwise they are
  deferred behind a tool search.
- The settings use permission mode `default` with `mcp__edytlab` allowed. Auto mode runs a safety check that fails
  against the dummy server.
- On 2026-12-21 the owner's key refused interactive Claude Code with "Credit balance is too low" while `claude -p` and
  plain API calls worked. That is why the first cut uses `STYLE=p`.
