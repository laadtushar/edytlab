# Brief: edit an audio project from Claude Code

SOP stage 1. Written 2026-12-20. Approved by the owner on 2026-12-21, with the recommended angle and answers below.

| Field | Value |
|---|---|
| Idea | **#2** in `marketing/video-research-2026.md` section 6, "Edit audio from Claude Code or Claude Desktop" |
| Slug | `edit-from-claude-code` |
| The one message | Add `edytlab-mcp` to Claude Code with one command, ask for an edit in the terminal, and the change is in your edytlab project, where you can hear it and undo it. |
| Pillar (`brand-voice.md`) | 2, "The AI never touches your audio" (the tools do the edit on your computer), with 3, "Nothing is lost" (each edit is an undoable step) |
| Audience | People who already use Claude Code (or Claude Desktop) and make audio now and then: podcast editors, developers who record, musicians who code. They know what a terminal and an MCP server are. |
| Voice | **No voice** (recommended). The terminal text is the story and people read it with the sound off. |
| Call to action | One: the README section "Use edytlab from another agent" (`https://github.com/laadtushar/edytlab#use-edytlab-from-another-agent-mcp-server`), in the post. End card: `edytlab.com`. The post text says the installers are unsigned (accuracy rule); the video does not. |

## Platforms

Frames and lengths from research file section 7.

| Platform | Frame | Length of this cut | Platform maximum |
|---|---|---|---|
| X | 16:9, 1920x1080 | 45-60 s (60 s or less loops by itself) | 140 s without Premium |
| LinkedIn | 1:1, 1080x1080, and 16:9 | 45-60 s | 15 min (organic) |
| Reddit (r/ClaudeAI, r/ClaudeCode; each sidebar read on the day) | 16:9 | 45-60 s | organic unverified; ads 15 min, video in comments 3 min |

The 1:1 cut is a reframe of the 16:9 master: terminal on top, app below.

## Hook

**Plain hook (research file):** "Your coding agent can edit audio now." Recommended change: drop "now" (it goes stale) and "coding agent" (jargon outside dev subs): **"Claude Code can edit your audio project."**

## Angles

| Rank | Angle | First second | Outline | Why this rank |
|---|---|---|---|---|
| **1 (recommended)** | **Contrarian, a limit first** | "Claude Code can't hear audio. It can still edit it." | `claude mcp add` line, one request ("fade in the first second of the vocal track"), the tool call in the terminal, then the project opened in edytlab with the fade drawn and playing. End: "The edit is done on your computer." | Starts with something a developer knows is true, then shows why it does not matter: the tools do the audio work and the model reads what they report. The same shape as the r/ClaudeCode post below ("Claude code can't read reddit, so i built an MCP..."), which scored 2,693. |
| 2 | Trust | "Claude Code made the edit. The undo is in edytlab." | Edit in the terminal, open the project, press undo, the fade is gone. | Answers the fear of an agent changing your files. Needs the window's undo on film, which a test already checks (`edit_mode.rs`). |
| 3 | Before/after | "Export. Open the editor. Fade. Export again." crossed out, then one terminal line | The manual round trip as four quick title cards, then the one line. | The Figma reel's "old way / new way" shape. Costs 2-3 s before any real footage. |
| 4 | Pattern interrupt | First frame is the waveform changing, with "That fade was typed in a terminal." | Rewind to show how. | Strong first second; the rewind adds an edit point the motion kit discourages ("no hard cut inside one feature"). |
| 5 | Founder (owner's call) | "I wanted to edit audio without leaving Claude Code." | Same footage. | Only if the owner says it or approves it. |

**Hook variant drawn from the references:** "Claude Code can't hear. It edits audio anyway." (the limit-first title of the r/ClaudeCode MCP post), or "One line in the terminal. Your audio project changes." (the one-command setup that the Blender and Figma MCP posts lead with).

**First-person options (owner's call, never written as fact):** "I live in Claude Code, so I made my audio editor work from there." or "I built this so I could edit a podcast without leaving the terminal." Neither is used unless the owner picks it.

## Footage

| Shot | Source | Status |
|---|---|---|
| A terminal: `claude mcp add edytlab -- edytlab-mcp --project ~/Music/<fixture project>` | Real Claude Code CLI on the release binary. No story films a terminal today (research file section 1). | **new story**: a terminal recording (x11grab of an xterm, or asciinema rendered in the studio). Needs a recorder for a non-app window; propose it in the story PR. |
| One request in Claude Code and its tool call | Real Claude Code with the real model | **new story**. Cost metering differs from the SOP: Claude Code talks to its own provider, not through `claude-proxy.mjs`, so the cost is read from `claude -p --output-format json` (`total_cost_usd`) and saved beside the take. Owner decision below. |
| The project opened in edytlab: the fade on the waveform, then played | e2e-native story on the release build | **new story**. The window and `edytlab-mcp --mode edit` cannot hold one project at once (`docs/agents/mcp-server.md`, "The lock"), and the server holds the lock for the life of its process (same file, "Modes and tiers": `edit` "Holds the project's lock for the life of the process"). Claude Code runs the server as a stdio child for as long as its session is open, so editing with the window closed is not enough. The shot is: edit in Claude Code with the window closed, then exit Claude Code, which stops the server and releases the lock, then open the project in the app. The window does not re-read the head while open, so it is opened only after the edit. |
| Undo in the app (angle 2 only) | e2e-native story | **new story** |
| Claude Desktop | Claude Desktop runs on the owner's Mac or Windows machine, not in this Linux session | **owner**, only if the cut names Claude Desktop |

Rules for every shot: synthetic fixture audio (a generated voice-like or music fixture), no account name, email or key on screen (the Claude Code header shows the signed-in account: crop or mask it), the status bar's version masked, "real app · real Claude" on app shots, typing sped up with an "N× speed" badge.

## References

| Reference | Pattern | Takeaway | Status |
|---|---|---|---|
| r/ClaudeCode, "Claude code can't read reddit, so i built an MCP that passes bot checks, without a browser (~200MB peak RAM)", <https://reddit.com/comments/1yb2j3z> (2,693 points) | Limit first, then the fix; the one-line `claude mcp add` in the post body; one number in the title | Lead with what Claude Code can't do; put the setup line on screen | read (post text) |
| Product Hunt, Monet, "Edit Videos and Design Images with Claude Code and Codex", <https://www.producthunt.com/products/monet-5> | Maker: "every 'AI video editor' I tried felt like a chatbot bolted onto a timeline" | The closest comparable: a media editor driven from Claude Code. Its line is a personal frustration, not a feature list | snippet |
| Figma Weave reel "Weave tools, now via MCP", <https://www.instagram.com/reel/Db5wP5qAMS5/> | "Connect your agent → Ask it → get the creative back without leaving the chat" | Three steps, no more; 106,009 plays | read (caption) |
| `ahujasid/mcp-for-blender` README, <https://github.com/ahujasid/mcp-for-blender> | Quickstart is the one `claude mcp add` line, then the Claude Desktop JSON | Show the exact command; Desktop as a second, smaller mention | snippet |
| r/ClaudeAI, "Claude Code is insane. My entire self-hosted Netflix is 17 MB.", <https://reddit.com/comments/1xzcsdg> (4,754 points) | One concrete number in the title, plain lower-case voice, "here's what actually shipped" | One specific detail beats a list; for us the detail is "one command" | read (post text) |
| r/ClaudeAI, "My game got removed from gamedev subs for using AI, so here's exactly how I made it with Claude", <https://reddit.com/comments/1xul18m> (3,298 points) | Open about AI use, a story with a time span ("about 5 weeks") | If the owner posts with a founder line, keep it this plain and specific | read (post text) |

## Remotion pieces

- **Code Hike template** (<https://www.remotion.dev/templates/code-hike>): animated code blocks. Fits a title card that shows the `claude mcp add` line big and readable over the terminal shot. Only for the command, never to redraw the model's reply (that must be the real take).
- Not used: "On-Screen Messages" (iMessage bubbles, <https://www.remotion.dev/elements/storytelling/on-screen-messages/>): a redrawn chat is not footage, and the SOP wants the real app and the real model. It also needs Remotion 4.0.542+ to install through the CLI (the studio's seed is 4.0.534), which waits on the owner's licence confirmation.

## Owner decisions

1. **Approve the brief and pick an angle.** Recommended: angle 1, "Claude Code can't hear audio. It can still edit it."
2. **When to film.** Only after the release that carries `edytlab-mcp` is published and verified (Release day step 5), on that release's binary. Recommended: yes, as the research file already says.
3. **Claude Code only, or Claude Desktop too.** Desktop footage needs the owner's own machine and has not been run by anything here. Recommended: Claude Code only on film; the post may say "also works in Claude Desktop" once the owner has tried it once.
4. **Cost metering.** Claude Code does not go through `claude-proxy.mjs`, so its spend is read from `claude -p --output-format json` and saved with the take, with a cap the owner sets. Recommended: accept, cap USD 5 for the story.
5. **A terminal recorder** (a new piece of the e2e-native suite or a rendered asciinema cast). Recommended: x11grab of an xterm, so the terminal is real footage at the same frame rate as the app.
6. **Voice.** Recommended: none.
7. **A first-person line.** Options above, or none.
