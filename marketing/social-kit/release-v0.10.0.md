# v0.10.0 release text: X thread, LinkedIn, and "use edytlab from Claude Desktop"

Written 2026-12-20 for the v0.10.0 release, before it was published: check
its page before you post. The newsletter and Discord text for this release
are in [`more.md`](more.md) section 7; the GitHub release notes are in
[`release-notes-v0.10.0.md`](release-notes-v0.10.0.md). Same rules as
[`../README.md`](../README.md) and the voice of
[`../brand-voice.md`](../brand-voice.md). The headline is edytlab-mcp; ALAC
and the fixes go to the link.

**Links:**
download <https://github.com/laadtushar/edytlab/releases/latest> ·
v0.10.0 <https://github.com/laadtushar/edytlab/releases/tag/v0.10.0> ·
setup <https://github.com/laadtushar/edytlab#use-edytlab-from-another-agent-mcp-server> ·
changelog <https://edytlab.com/changelog>

**What to attach:** nothing recorded shows edytlab-mcp yet. Post text only,
or a screenshot you take yourself of Claude Desktop with the edytlab tools
connected. Do not attach a DJ reel to these posts: none of them shows this.

---

## 1. X thread (5 posts)

Every post is 280 characters or fewer (counted by script; X counts any link
as 23). Links go in the last post.

**1/5**

```
You already have an AI app open all day. Now it can edit your audio.

edytlab v0.10.0 ships edytlab-mcp: it hands edytlab's editing tools to Claude Desktop, Claude Code or any other MCP client, one project at a time.
```

**2/5**

```
You pick how much it may do.

Read mode only looks: tracks, loudness, tempo.
Edit mode changes the project, and every edit is a step you can undo in edytlab.
Full mode can also export, into a folder you allow.
```

**3/5**

```
It makes no network request and needs no API key of its own. Your audio stays on your computer. The app you connect decides what its model sees of the results.

Long edits report progress and can be cancelled. Your edytlab skills show up as prompts.
```

**4/5**

```
One rule: while it edits a project, edytlab can't open that same project, and the other way round. Close it in the app or use read mode.

Also new: Apple Lossless (ALAC) M4A import on every platform, Linux included.
```

**5/5**

```
It's in every installer, plus a standalone download. Free and open source (MIT). The installers are unsigned, so expect a first-launch warning.

Set it up: https://github.com/laadtushar/edytlab#use-edytlab-from-another-agent-mcp-server
Download: https://github.com/laadtushar/edytlab/releases/latest
```

**Single post:**

```
edytlab v0.10.0: your AI app can now edit audio on your computer. edytlab-mcp serves its editing tools to Claude Desktop, Claude Code or any MCP client, one project at a time, and every edit can be undone. No API key, no upload.

https://github.com/laadtushar/edytlab#use-edytlab-from-another-agent-mcp-server
```

---

## 2. LinkedIn post (v0.10.0)

About 190 words. LinkedIn de-prioritises links in the body, so the links go
in the first comment.

```
Most of us already keep an AI app open all day. Until now, if you wanted it to edit audio, you had to leave it and open an editor.

edytlab 0.10.0 changes that. It's a free, open-source audio editor you drive by chatting with an AI, and it now comes with edytlab-mcp: a small program that hands its editing tools to Claude Desktop, Claude Code or any other app that speaks MCP.

You point it at one project and choose how far it may go. Read mode only looks: it lists tracks, measures loudness, analyses tempo. Edit mode can change the project, and every edit becomes a step in the project's history, so you can undo it in edytlab later. Full mode can also export, into a folder you allow.

The part I care about most: it makes no network request and needs no API key of its own. Your audio stays on your computer.

It ships in every installer for macOS, Windows and Linux. This release also opens Apple Lossless files on every platform.

Which app would you connect it to first?

#OpenSource #MCP #AudioEditing
```

**First comment:**

```
Set it up (the README has the lines for Claude Desktop and Claude Code): https://github.com/laadtushar/edytlab#use-edytlab-from-another-agent-mcp-server
Download (the installers are unsigned, so macOS and Windows warn on first launch): https://github.com/laadtushar/edytlab/releases/latest
```

---

## 3. "Use edytlab from Claude Desktop" (the MCP how-to post)

For a blog, dev.to, a LinkedIn article, a GitHub Discussion or the
r/ClaudeAI-style communities (read each one's self-promotion rule first).
About 380 words plus the config. The config is for macOS; on Linux use
`/usr/bin/edytlab-mcp` from the `.deb` or the standalone archive (the
AppImage keeps it inside the image, so it has no stable path), and on Windows
the `edytlab-mcp.exe` beside the app.

Title options:

1. `Use edytlab from Claude Desktop`
2. `Ask Claude Desktop to edit your audio, on your computer`

Body:

````
You're in Claude Desktop, talking through an episode or a set. You'd like to ask it to check the loudness, trim the silence, or bring one track in under another. Now you can, without leaving the conversation.

edytlab is a free, open-source audio editor you drive by chatting with an AI. From v0.10.0 it comes with edytlab-mcp, which hands edytlab's editing tools to Claude Desktop, Claude Code or any other MCP client. One server serves one project.

**Set it up in Claude Desktop**

1. Install edytlab v0.10.0. The installers are unsigned, so macOS and Windows warn on first launch: https://github.com/laadtushar/edytlab/releases/latest
2. Open Claude Desktop's config file (Settings → Developer → Edit Config) and add an entry:

```json
{
  "mcpServers": {
    "edytlab": {
      "command": "/Applications/edytlab.app/Contents/MacOS/edytlab-mcp",
      "args": ["--project", "/Users/you/Music/my-project", "--mode", "edit"]
    }
  }
}
```

3. Close that project in edytlab if it's open, then restart Claude Desktop.

In Claude Code it's one line: `claude mcp add edytlab -- edytlab-mcp --project ~/Music/my-project` (give the full path if edytlab-mcp isn't on your PATH).

**Pick a mode**

- `read` only looks: it lists the session, measures, analyses and previews. It works while edytlab has the project open.
- `edit` (the default) also changes the project. Every edit is a step in the project's history, so you can undo it in edytlab.
- `full` can also export files and rewrite history. Exports go only to the project's exports folder, or a folder you name with `--export-dir`.

Claude Desktop's own approval prompt still applies on top of the mode.

**What stays on your computer**

edytlab-mcp makes no network request and needs no API key. The editing runs on your machine and your audio isn't uploaded. Claude Desktop decides what its model sees of the results, the way it does for any tool.

**Good to know**

- While the server edits a project, edytlab can't open that project, and the other way round. Use read mode if you want both at once. After an edit, reopen the project in edytlab to see it.
- Your edytlab skills show up as prompts. The project's tracks, buses, markers and history are there as resources.
- Long edits report progress, and you can cancel one.
- To work on another project, add another entry with its own `--project`.

The full setup, every flag and where the binary lives on each platform: https://github.com/laadtushar/edytlab#use-edytlab-from-another-agent-mcp-server

Tell me what you ask it first.
````

---

## Notes (not part of the posts)

- Every claim is from the v0.10.0 changelog entry (`website/app/changelog/page.tsx`
  on the release branch), README "Use edytlab from another agent (MCP
  server)", `docs/agents/mcp-server.md` and ADR 0010. The binary's paths are
  from "edytlab-mcp ships both ways" in `docs/agents/ci-release.md`: the
  macOS and `.deb` paths were read from a release dry run; the Windows install
  folder is the bundler's default and unconfirmed until a real install, so no
  post quotes it.
- Left out on purpose: which tools are in which mode (the tier lists are
  pinned in `crates/mcp-server/src/tier.rs` and may grow), a tool count, and
  any model name. `transcribe`, `batch_apply` and `apply_recipe` are served
  in no mode, and `separate_stems` (edit mode) only works once the stem model
  was downloaded in edytlab; say so if someone asks.
- "Settings → Developer → Edit Config" is Claude Desktop's own menu path
  (<https://modelcontextprotocol.io/docs/develop/connect-local-servers>, checked 2026-12-20); check it against the
  current Claude Desktop before you post.
- The X thread and LinkedIn post name v0.10.0 and say the installers are
  unsigned: they are text for the owner, not media, so the evergreen media
  rules allow it (see "Known exceptions" in `../README.md`).
