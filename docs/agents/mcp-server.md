# The MCP server (`edytlab-mcp`)

Read before touching `crates/mcp-server`: a mode or tier, the path resolver, the cross-process lock, progress or cancel, a resource, a prompt, or what `edytlab-mcp` is allowed to link. The decisions and their reasons are in ADR 0010 (`docs/adr/0010-mcp-server-mode.md`); this guide is the working rules.

## What it is

One process serves one project over stdio MCP: `edytlab-mcp --project <dir> [--mode read|edit|full] [--import-dir <dir>]... [--export-dir <dir>]...` (crate `mcp-server`, library `mcp_server`, binary `edytlab-mcp`).
From source: `cargo run -p mcp-server --bin edytlab-mcp -- --project <dir> --mode read`.

- Stdout carries only MCP messages; a refusal at launch goes to stderr with exit status 2, and the server exits when stdin closes.
- `--project` has no default, because the window holds `default-project` from launch. Another project is another server entry in the host's config.

Every call goes through `tools::Shared::dispatch(name, args, "", Some(&allowed))` with the default registry, the project's store, a fresh engine and an empty clipboard (lost on restart). The server takes no lock of its own and calls no tool directly.

- It never loads `~/.edytlab/mcp.json`, so the app's own MCP client tools (`<server>__tool`) are never re-exported; a test asserts no served name contains `__`.
- `rmcp` is pinned to an exact version in `crates/mcp-server/Cargo.toml`: 3.x broke from 2.x, so read its changelog on each bump.

## Modes and tiers (`crates/tools/src/tiers.rs`)

The tier lists and the path resolver live in `tools` (`tools::tiers`, `tools::confine`) so the web server of ADR 0013 shares them; this crate re-exports them as `mcp_server::tier` and `mcp_server::paths`, and its tests still check them.

- `read`: the `READ` list. The store is opened read-only for every call (`Store::open_read_only`) and re-reads the head each time, so it works beside the window and sees the window's last saved head. It takes no lock.
- `edit` (the default): `READ` plus `EDIT`, mutating tools that stay inside the project. Each appends a session node, so every edit is undoable. Holds the project's lock for the life of the process.
- `full`: `edit` plus `FULL`: the tools that write a file the caller names (`render_final`, `export_transcript`, `export_recipe`, `export_multiple`) and the two that rewrite or move history (`compact_session`, `revert_to`). Holds the lock. Never the default.
- In no tier: `batch_apply` and `apply_recipe` (their paths come from inside a recipe, which a pre-dispatch check cannot see) and `transcribe` (it may need a model download, and this server makes no outbound request). `separate_stems` is in `edit` but never downloads its model: without the one the user downloaded in edytlab it answers with a tool error that says so. Pinned as `NOT_IN_FULL` in `tests/tiers.rs`.
- The tier lists are names pinned in source, not computed. **A tool is in no tier until someone classifies it**, so a new tool cannot reach a lower tier by being forgotten. Counts are never copied here: `Mode::tools()` and the registry give them.
- `--tools` (narrowing a tier) is not built; ADR 0010 question 10 is still open.
- The tool list is fixed for the life of the process. Annotations: `readOnlyHint` comes from `mutates()`, `destructiveHint` is set for the `FULL` additions. Hosts may show them; nothing relies on them.

## Paths (`crates/tools/src/confine.rs`)

One resolver, `Roots`, rewrites every path argument to an absolute path before dispatch, or refuses with a message the model can read. It canonicalises, so `..` and a symlink out are judged by where they land, never by spelling (the lesson of #653 and `FolderId`).

- **Reads** (`READ_PATH_ARGS`: `analyze_track`, `diarize`, `load`, `punch_in`'s `take_path`, `separate_stems`, and `transcribe`, which only the web server serves): the project root and each `--import-dir`. A relative path is joined to the project root.
- **Writes** (`WRITE_PATH_ARGS`, and `WRITE_DIR_ARGS` for `export_multiple`'s `output_dir`): `<project>/exports/` and each `--export-dir`. Never `.audiograph/`, `derived/` or `generated/`, which belong to the audio store (`docs/agents/audio-store.md`). The resolver creates the folder of an allowed write. `export_multiple` joins its folder to the project itself, so it is handed a project-relative one and an `--export-dir` outside the project is refused for it.
- `destination::refuse_project_audio` still runs inside the tools; the resolver runs first and does not replace it.

## The lock

The first write open of a folder in a process takes an exclusive advisory lock, in `session::live` (`open_shared`, `open_private`; `docs/agents/tauri-conventions.md`, "One live Store per project folder" has the full rules).

- The lock file is not in the project: it is `<volume>-<index>.lock`, named by the folder's `FolderId`, in `edytlab/locks/` under the per-user local data folder, with the holder's name in a `.holder` note beside it.
- It excludes processes of the same user on the same machine only. A second process gets `Error::OpenElsewhere` naming the holder: the window and `edytlab-mcp --mode edit|full` exclude each other, and `--mode read` works with either.
- The server opens with `Store::open_shared_strict`, so a folder that cannot be locked is refused (the window opens it anyway with one warning).
- A window from before the lock (before v0.10.0) does not take it, so `edit` and `full` print one note on stderr at start saying so.
- After a server edit the window shows it when the project is reopened: the window does not re-read the head while it is open.

## Progress and cancel (`src/progress.rs`)

The server registers one `tools::progress` sink and forwards each event as `notifications/progress` to the in-flight calls that sent a `progressToken` (the sink carries no call id, so overlapping long calls hear each other's steps). `progress` rises on every notification, with `total` when the tool gave one.

- `rmcp` cancels a request's token on `notifications/cancelled`; the handler then calls `progress::request_cancel` (process-wide, only while that call still runs), and the tool stops at its next checkpoint and appends no node. A cancel that arrives before the tool calls `progress::begin` is cleared by it.
- A long tool reports with `progress::begin`, `report` and `cancelled`; `tests/progress_cancel.rs` shows the contract.

## Resources and prompts

Both are served in every mode.

- **Resources** (`src/resources.rs`): `edytlab://project/tracks`, `buses`, `markers` and `history`. The first three are the lines `tools::session_lines` writes, whole rather than paged, read through `tools::head_state`, so a resource and `list_session` cannot disagree. History is one line per node, oldest first, with the whole hex id (what `fork_node` and `revert_to` take), its parent and `(head)` on the head. An unknown URI is a protocol error; a project with no node reads as empty lists. Resources are for the person: a model must be able to do everything with tools, because a host may not let it read a resource unprompted. A new `session_lines` kind would need a resource. The session block (`ai::session_context`) is not served.
- **Prompts** (`src/prompts.rs`): one per enabled skill in `~/.edytlab/skills/` (`<home>/.edytlab/skills`, `std::env::home_dir`: `HOME` or `USERPROFILE`; there is no flag), bundled and the user's own, loaded with `skills::SkillLibrary::load_from` at each list and get. The server holds no copy of a skill, so a skill's text changes in `bundled_skills.rs` only. No folder (the window never ran) means no prompts. They take no arguments.

## Keeping it small

`crates/mcp-server` depends on `tools`, `session`, `audio-engine`, `skills` and `rmcp`, and not on `ai`, `mcp`, `reqwest` or `keyring`: the claim "makes no outbound request" is the privacy page's, and `tests/dependency_tree.rs` is what keeps it true. A change that adds a dependency or a network call also changes `website/app/privacy/page.tsx`.

## Adding a tool

1. Classify it in `crates/tools/src/tiers.rs`: `EDIT` if it appends a node and writes only inside the project, `FULL` if it writes a caller-named file or rewrites history, `NOT_IN_FULL` (in `tests/tiers.rs`) if neither is safe. Keep each list alphabetical.
2. If it has a string argument that names a file or folder, add it to `READ_PATH_ARGS`, `WRITE_PATH_ARGS` or `WRITE_DIR_ARGS` in `crates/tools/src/confine.rs`. `tests/tiers.rs` walks every schema `edytlab-mcp` or the web server serves (`tiers::web()`) and fails on a path-like argument (`path`, `out_path`, `output_dir`, `input_dir`, `recipe_path`, `file`) with no entry.
3. A read-only tool also goes in `tools`' `READ_ONLY` list (`crates/tools/tests/read_only_tools.rs`) and in `READ`; the tier test compares the two.
4. A tool that can run long calls `progress::begin`/`report`/`cancelled`.

Done when the commands in "Tests to run" pass.

## Tests to run

`cargo test -p mcp-server` (the whole crate), and after a change to a tool, tier or path also `cargo test -p tools --test read_only_tools --test off_lock_tools`. The files: `tiers.rs` (the pinned lists against the registry), `write_paths.rs`, `read_only_dispatch.rs`, `edit_mode.rs` (the second process refused in both orders; the window's undo reaches the head from before the server's nodes), `full_mode.rs`, `progress_cancel.rs`, `resources_prompts.rs`, `stdio_end_to_end.rs` (the binary driven as a legacy and a modern MCP client), `dependency_tree.rs`. The stdio tests start the real `edytlab-mcp`, so a change that breaks launch shows there.

## Docs that copy this

README ("Use edytlab from another agent"), `docs/architecture.md` (section 10, "The MCP server"), the site's developer guide and privacy page, ADR 0010's stage list. How the binary reaches the user (the sidecar in each installer, the three release archives, each platform's path) is in `docs/agents/ci-release.md`.
