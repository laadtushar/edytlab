# Claims: edit an audio project from Claude Code

Every claim the brief implies, where it is true, and how sure. Checked 2026-12-20 on `origin/main` at `2bd85e0d` (the release commit).

[Certain] = checked in code, a test or a command I ran. [Likely] = follows from code or docs I read, not run end to end. [Guessing] = not checked.

## What I ran

All on Linux in this session, with `edytlab-mcp` built from `2bd85e0d` (`cargo build -p mcp-server --bin edytlab-mcp`, debug):

1. `cargo test -p mcp-server`: every test file passed (`dependency_tree` 2, `edit_mode` 9, `full_mode` 6, `in_process` 13, `progress_cancel` 2, `read_only_dispatch` 1, `resources_prompts` 5, `stdio_end_to_end` 5, `tiers` 9, `write_paths` 4; 0 failed).
2. A stdio client of my own against the binary: `initialize` answered `serverInfo {name: "edytlab", version: "0.10.0"}`; `tools/list` gave 106 tools in `edit` and 13 in `read` (counts are evidence only, never media).
3. `claude mcp add -s project edytlab -- <binary> --project <dir> --mode read` wrote `.mcp.json`; `claude mcp list` listed it as "Pending approval" (project-scope servers wait for the user to approve them in an interactive `claude`).
4. **Real Claude Code, real model**, headless: `claude -p --mcp-config .mcp.json --strict-mcp-config --allowedTools mcp__edytlab__list_session "...track names..."` answered "The project has one track: tone-alac" (3 turns, USD 0.164). Then in `edit` mode, `--allowedTools mcp__edytlab__list_session,mcp__edytlab__fade`, "fade in track 0 over its first second": it answered "I added a linear fade-in from 0.00s to 1.00s on track 0, saved as a new session node that you can undo in the edytlab window" (3 turns, USD 0.172). Reading the server's `edytlab://project/history` resource afterwards showed the new node, `"fade In 0.00s–1.00s on track 0"`, as the head, with the load as its parent.

Total model spend for these checks: USD 0.34.

## Claims in the media

| # | Claim | Where it is true | Confidence |
|---|---|---|---|
| 1 | One command adds edytlab to Claude Code | `claude mcp add edytlab -- edytlab-mcp --project <dir>`: README "Use edytlab from another agent"; run 3 above. A project-scope entry then needs one approval in an interactive `claude`; the default (local) scope does not ask that way (Claude Code docs, not checked here) | [Certain] for the command; [Likely] for "no extra step" in the local scope |
| 2 | You ask in plain words and Claude Code makes the edit | Run 4 above | [Certain] |
| 3 | The edit is in your edytlab project | Run 4 (history resource); `edit_mode.rs` `an_edit_appends_a_node_a_reopened_store_reads_and_undo_still_reaches_the_old_head` | [Certain] |
| 4 | You see it in the app after opening the project | `docs/agents/mcp-server.md` ("After a server edit the window shows it when the project is reopened"); README; filmed 2026-12-21 (`takes.md`): the v0.10.0 window opened the project after the real terminal take and drew and played the fade | [Certain] |
| 5 | You can undo it in edytlab | The same `edit_mode.rs` test checks the store's undo reaches the head from before the server's node; the window's Undo button on it is not run here | [Likely] |
| 6 | Claude Code cannot hear audio; the tools do the audio work | The server serves edytlab's tools; the model gets text results (run 4 replies were text; `list_session` returns text lines). `crates/mcp-server` links no `ai` crate (`dependency_tree.rs` `no_agent_no_client_no_keychain_no_tls_stack`) | [Certain] that the server sends no audio to the model; "cannot hear" refers to this setup |
| 7 | The edit is done on your computer; the server makes no network request | `dependency_tree.rs` `no_http_client_is_linked`; `docs/agents/mcp-server.md` "Keeping it small"; README ("It makes no network request and needs no API key") | [Certain] for the server; Claude Code itself talks to its model provider |
| 8 | Works with Claude Desktop | README and `website/app/docs/developer-guide/page.tsx:170` say so (the same command in Desktop's `mcpServers`). The stdio tests drive the binary as a legacy and a modern MCP client (`stdio_end_to_end.rs`), not as Claude Desktop | [Likely]; not run (no Claude Desktop here) |
| 9 | Edit mode and an open window on the same project exclude each other | `edit_mode.rs` `a_server_is_refused_while_the_window_has_the_project`, `the_window_is_refused_while_an_edit_server_has_the_project` | [Certain] (so the footage closes the window first) |
| 10 | "real app · real Claude" | True for run-4-style footage; the app shot must come from a real-model take | rule for stage 3 |

## Claims the brief must not make

- No tool count, no "every tool" (106 in `edit` is a count that grows; `batch_apply`, `apply_recipe` and `transcribe` are in no tier: `docs/agents/mcp-server.md`).
- Not "exports from Claude Code" unless the take uses `--mode full` (`edit` refuses `render_final`: `an_edit_server_refuses_an_export_and_a_history_rewrite`).
- Not "transcribes from Claude Code" (`transcribe` is in no tier).
- Not "live: the window updates as Claude edits" (it does not re-read the head while open; live editing is a planned later record, ADR 0010 question 8).
- Not "Cursor" or any host not shown.
- No model name, no version.

## Release gate (evidence, not media: C1 hits in this section are expected)

| Check | Result |
|---|---|
| `edytlab-mcp` shipped | "Shipped in" table, `docs/agents/ci-release.md`: "`edytlab-mcp`, the MCP server, in the installers (#762) \| v0.10.0". Changelog v0.10.0 entry (`website/app/changelog/page.tsx`): "New: edytlab-mcp serves edytlab's tools to Claude Desktop, Claude Code or any other MCP client..." [Certain] on `main` |
| v0.10.0 published | **Not yet** at 22:40 UTC on 2026-12-20: `releases/latest` was `v0.9.5`; `v0.10.0` was a draft with 6 of its 9 assets. The README still says "On `main`; not in the latest release (v0.9.5)". The research file's own condition holds: say it only once a release carries `edytlab-mcp`. Record after Release day step 5 passes. |
| Install paths | macOS and Linux `.deb` read from a dry run (#1081); the Windows folder is unconfirmed until a real install (`docs/agents/ci-release.md`). Do not show a Windows path on screen until it is confirmed. |

## Failed or unshipped

- Not released yet (gate above). Since then v0.10.0 was published (2026-12-21 13:21 UTC) carrying `edytlab-mcp`, and the takes use that release's binary.
- Claude Desktop is not verified by anything run here.
- The window's undo of a server edit is checked at the store level only.
