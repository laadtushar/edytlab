---
title: "0012. A Tauri-free app-core crate holds the application's state and logic"
sidebarTitle: "0012 App core"
---

Status: Accepted, 2026-12-20. Refs #389 and [`docs/saas-evaluation.md`](../saas-evaluation.md) §4(a).

## Context

Everything the commands do lives in the desktop crate (`apps/desktop/src-tauri`), which links Tauri.
`edytlab-cli` and `edytlab-mcp` already run the agent stack without it, but neither can reach the
application layer: `AppState`, opening a project, the provider settings, the ChatGPT session, the
window's mix and the rest sit beside the `#[tauri::command]` functions that call them. A hosted
server would have to copy that layer or link a GUI toolkit.

Most of the layer does not use Tauri. A scan at `fa4ca2db` found 14 modules, about 17,000 lines,
whose only ties to it were four items in `commands/` and two `tauri::async_runtime::spawn` calls.

## Decision

A crate `crates/app-core` (package `app-core`, library `app_core`) holds the application's state and
logic, and has no Tauri in its dependency tree (`cargo tree -p app-core` names nothing of it).

- The desktop commands stay `#[tauri::command]` functions, and become thin over the core as their
  bodies move in. A command attribute never goes in `app-core`.
- The desktop crate re-exports each moved module under its old path (`crate::state::AppState`,
  `crate::agent_settings`, ...), so the commands and the integration tests did not change.
- Background tasks go through `app_core::runtime::in_background`. The host registers its runtime
  once (`set_spawner`; the desktop passes Tauri's), so the app's tasks run where they always ran.
  With none registered they run on a runtime of the crate's own, never on "whatever runtime the
  caller is in", because a command that is not `async` runs on the main thread, in no runtime.
- `tests/main_thread_commands.rs` scans `crates/app-core/src` as well as `src-tauri/src`, with its
  lists and rules unchanged, so a function that moved is still found.

## What this PR moves

The 14 modules that were already nearly free of Tauri: `state`, `open_project`, `project`, `punch`,
`agent_settings`, `events`, `window_mix`, `reclaimer`, `compare`, `settings`, `mcp_tool`,
`chatgpt`, `crash_reports` and `bundled_skills` (with `pre_manifest_skills.json`). What they took
from `commands/` moved with them: `CommandError`, `CmdResult`, `lock_std`, `edytlab_home` and
`no_agent_error` (`app_core::error`), and `ProjectInfo`, the batch-load and render-warning shapes
and the orphan sweep (`app_core::support`). Behaviour is unchanged.

## Later pull requests

- Move the command bodies in, so each `#[tauri::command]` is a shim.
- A `Host` trait for what the commands take from Tauri: the event sink (`emit`), the asset-scope
  grants (`allow_assets_in_dir`, `allow_asset_file`) and the keychain.
- Rename `AppState` to `Workspace`, minus whatever is process-wide.
- The axum server that calls the same bodies.

## Considered and rejected

- **Name it `core`.** It is the name of one of Rust's own crates.
- **Grow `edytlab-cli` into the host.** It is a binary with one turn's wiring; the application
  state is a library concern, and the desktop must share it.
- **Move the commands first, the state later.** The bodies call the state on every line, so they
  could not leave until it had.

## How we will know

`cargo tree -p app-core` has no `tauri` in it and `git grep "tauri::" crates/app-core` finds no
code. `cargo test -p app-core` runs the moved modules' tests; `cargo test -p edytlab-desktop` runs
the command tests and `tests/main_thread_commands.rs`, which still finds `run_track_tool`,
`all_tool_names` and `apply_blacklist` in the new place.
