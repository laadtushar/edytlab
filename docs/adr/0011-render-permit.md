---
title: "0011. Renders are limited by a named permit, not by an Engine lock"
sidebarTitle: "0011 Render permit"
---

Status: Accepted, 2026-12-19. Supersedes the sentence in [0003](./0003-rendering-a-node.md) that keeps
`Engine` "for now"; the rest of 0003 stands.

## Context

`audio_engine::Engine` was a unit struct with no state, held as `Arc<Mutex<Engine>>` in `AppState`,
the dispatcher's `ToolContext`, `Shared` and the agent. Its only effect was to serialise renders.
That cost three things: the "store and engine locks in separate scopes" rule, a place in the lock
order of `release_replaced_project`, and the four guards (store, engine, clipboard, dispatcher) an
on-lock tool held for the whole call. Two tools bypassed it, so it did not even bound every render.

Issue #721 asked whether the lock limits the memory of concurrent renders. The measurement
(#960, `docs/specs/render-concurrency-721.md`, a direct-engine diagnostic on four CPUs) says it does
matter: peak RSS grows about linearly with concurrent renders (the 200-track approximation: about
171 MiB for one, 339 MiB for two, 675 MiB for four), and four at once ran no faster than one. So the
limit is worth keeping; the lock that happened to provide it is not.

## Decision

Option (b) of #721: replace the lock with an explicit limit inside `tools::render`.

- `render::MAX_CONCURRENT_RENDERS: usize = 1`, and `render::RenderPermit`, a small `Condvar`
  semaphore. `RenderPermit::acquire()` waits for a free permit; the permit is released on drop, so
  on a panic or an early return too, and a poisoned lock is ignored because the count is only ever
  changed under it. A permit is not `Send`, which lets `held_by_this_thread()` say whether the
  current thread is inside a render (the punch monitor's cancel tests use it).
- `render::render_to_wav(state, out, range)` takes a permit around
  `audio_engine::render_state_to_wav`. `render::node`, the `audition` and `export_multiple` tools
  and the punch monitor's cancellable range renders (`apps/desktop/src-tauri/src/punch.rs`, one
  permit for the pair) take one. Nothing else calls the renderer.
- `Engine` is deleted from `audio-engine`, `ToolContext`, `Shared`, `ai::Agent`, `AppState`, the
  MCP server and the CLI. `render::node` no longer takes it (`Access<Engine>` and
  `Error::Poisoned("engine")` go).
- Lock order: the store, then the dispatcher, then the clipboard, for a tool. A permit is taken for
  the renderer call only and never while `tools::render` holds the store.

### Behaviour difference

A tool that runs on the lock used to hold the engine lock for its whole call, so a render waited
for every such tool, and a tool that did not render still kept renders waiting. Now only the
renderer call is serialised: a long non-rendering tool no longer blocks a render, and an edit no
longer waits behind one. Two renders still never run at once, and a tool that renders twice (the
punch monitor's pair is one permit; `export_multiple` takes one per file) may let another render
run between its calls. Raising the limit is a one-line change, to be made only with the app-level
measurement #960 asked for and an explicit memory budget.

## Considered and rejected

- **Remove the limit (option a).** The measurement shows memory grows with concurrency and buys no
  speed.
- **Keep the mutex.** It limits renders only by accident, serialises more than renders, and forces
  a lock-order rule on every caller.
- **A counting semaphore from a crate.** The std `Mutex` and `Condvar` are enough, and the permit
  needs to ignore poisoning and report whether this thread holds one.

## How we will know

`cargo test -p tools --test render_node` covers the permit (one at a time, released on panic and
on drop, waiters woken). The desktop lock-rule tests in `open_project.rs` and `punch.rs` pass
without an engine, `main_thread_commands.rs` and `blocking_commands.rs` no longer name one, and
`git grep "state.engine\|lock_engine"` finds nothing.
