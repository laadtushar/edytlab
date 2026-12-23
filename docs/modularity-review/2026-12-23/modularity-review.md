# Modularity Review

**Scope**: The whole Rust workspace (`crates/*`), the Tauri backend (`apps/desktop/src-tauri`), the hosted server (`crates/web-server`) and the frontend's backend contract (`apps/desktop/src/lib`, `apps/desktop/e2e`), at `af3fcea` on `main`.  
**Date**: 2026-12-23

## Executive Summary

edytlab is a desktop audio editor driven by an AI agent: a model plans and calls about 115 deterministic editing tools that write non-destructive nodes into a session graph, with a React window over Tauri and, now, a hosted server that serves the same commands over HTTP. The [modularity](https://coupling.dev/posts/core-concepts/modularity/) of the domain core is mostly healthy: `session`, `audio-engine`, `audio-decoder` and the agent's model port (ADR 0007) meet through narrow contracts, and several recent seams (the decoder's `room` callback, `SecretStore`, the `Host` trait, the `LiveStore` type gate) are textbook [contract coupling](https://coupling.dev/posts/dimensions-of-coupling/integration-strength/). The system needs attention at the seams the hosted version is stressing. The most important finding is that per-user hosting policy (quota, render meter, memory budget, ML queue, path guard, progress sink) reaches the core `tools` and `audio-engine` crates through five thread-local "ambient" scopes and three process-wide settings rather than through the tool context, so the most [volatile](https://coupling.dev/posts/dimensions-of-coupling/volatility/) rules in the repository travel over its most implicit channel, and they fail open when a scope is missing.

## Coupling Overview

| Integration | [Strength](https://coupling.dev/posts/dimensions-of-coupling/integration-strength/) | [Distance](https://coupling.dev/posts/dimensions-of-coupling/distance/) | [Volatility](https://coupling.dev/posts/dimensions-of-coupling/volatility/) | [Balanced?](https://coupling.dev/posts/core-concepts/balance/) |
| ----------- | ----------------------------------------------------------------------------------- | ----------------------------------------------------------------------- | --------------------------------------------------------------------------- | -------------------------------------------------------------- |
| web-server / app-core → tools, audio-engine (per-user policy via thread-local scopes and globals) | [Functional](https://coupling.dev/posts/dimensions-of-coupling/integration-strength/), implicit | Cross-crate, two hosts, hidden runtime channel | High (13 commits changed these channels from 21 to 23 Dec) | No: Critical |
| frontend (TS) → backend commands (Tauri IPC and HTTP) | [Model](https://coupling.dev/posts/dimensions-of-coupling/integration-strength/), hand-mirrored | Cross-language, cross-process, now network | High (113 Tauri commands; the frontend changed in 72 of 395 code commits since 23 Oct) | No: Significant |
| tools ← ai, tiers, confine, web policy, tests, docs (what each tool *is*, by name) | [Functional](https://coupling.dev/posts/dimensions-of-coupling/integration-strength/), duplicated | Same crate to cross-crate to website | High (core subdomain; `tools` is the most changed crate, 135 of 395 code commits since 23 Oct) | No: Significant |
| tools → ai → window (tool result cards) | [Model](https://coupling.dev/posts/dimensions-of-coupling/integration-strength/), in-band string protocol | Cross-crate | Medium | No: Significant |
| ai agent policy ↔ ai provider plumbing (same crate) | [Contract](https://coupling.dev/posts/dimensions-of-coupling/integration-strength/) (ModelExchange port) | Same crate | High (vendor implementation volatility) | No: low cohesion, Minor |
| tools → session | [Model](https://coupling.dev/posts/dimensions-of-coupling/integration-strength/) | Cross-crate, same team, co-deployed | High (core) | Yes: strong but close |
| tools / audio-engine → audio-decoder (`decode_file_with_room`) | [Contract](https://coupling.dev/posts/dimensions-of-coupling/integration-strength/) | Cross-crate | Medium | Yes |
| ai agent loop → providers (ModelExchange, ADR 0007) | [Contract](https://coupling.dev/posts/dimensions-of-coupling/integration-strength/) | Same crate | High | Yes (see the cohesion note) |
| app-core → Host / SecretStore (desktop and server) | [Contract](https://coupling.dev/posts/dimensions-of-coupling/integration-strength/) | Cross-crate, two hosts | High | Yes |
| src-tauri / web-server → app-core registry | [Model](https://coupling.dev/posts/dimensions-of-coupling/integration-strength/) (same bodies, same JSON) | Cross-crate, guarded by `command_registry.rs`, `web_policy.rs` | High while 31 commands are still `NotMoved` | Yes, transitional |

## Issue: Hosted policy reaches the core through ambient thread-local scopes

**Integration**: web-server and app-core (`Workspace::in_command_scope`) → tools (`progress`, `confine`, `write_gate`, `ml_permit`, `audio_budget`, `output_size`, `render`) and audio-engine (`meter`)
**Severity**: Critical

### Knowledge Leakage

`ToolContext` (`crates/tools/src/dispatcher.rs:25`) carries the store, the user's message, the clipboard and the turn's whitelist, and nothing about the host. The per-user policy is held instead as fields of the workspace's dispatcher (path guard, write gate, render meter, progress sink, ML meter) and handed onward through five thread-local scopes that the dispatcher enters around each tool, so that a dispatcher a tool builds for itself, and the renderer, can find them: `confine.rs:307`, `write_gate.rs:36`, `progress.rs:139`, `ml_permit.rs:360` and `audio_engine/src/meter.rs:39`. Three more rules are process-wide settings a server sets once at launch: `audio_budget::BUDGET`, `ml_permit::SERVER` and `output_size::CEILING_BITS`. Most of this arrived between 21 and 23 Dec. The [integration strength](https://coupling.dev/posts/dimensions-of-coupling/integration-strength/) is [functional](https://coupling.dev/posts/dimensions-of-coupling/integration-strength/): the server and the tools must agree on rules that appear in no signature:

- which entry points must be wrapped, and in which order: the dispatcher nests all five (guard, write gate, render meter, progress, ML meter; `dispatcher.rs:754-782`), and `Workspace::in_command_scope` restates the first three in the same order and leaves out the other two (`crates/app-core/src/state.rs:705-733`);
- that a tool which runs other tools does so on the same thread: "sound only while a tool runs the tools it runs on its own thread" (`confine.rs:315-321`);
- that every render enters through one of `audio-engine`'s two public entry points (`meter.rs:5-7`);
- that a missing scope means "the desktop", so no meter, no gate and no budget is the same as "allow" (`audio_budget.rs:30`, `meter.rs:8-9`, `write_gate.rs:20`);
- that some tools word their answers by host: `ml_permit::models_are_the_operators()` switches the missing-model answers of `diarize` and `separate_stems` between a desktop sentence and a server sentence.

The trait contracts themselves (`RenderMeter`, `WriteGate`, the decoder's room callback) are good [contract coupling](https://coupling.dev/posts/dimensions-of-coupling/integration-strength/). The leak is the channel, which is implicit.

### Complexity Impact

A developer changing a tool has to hold, at once: the tool's audio logic, whether it runs off the lock (a staged store and fresh clipboard), whether it spawns a thread or builds its own dispatcher, the five scopes and three process-wide settings, the scopes' nesting order, and the rule that their absence means "allow". That is past the 4±1 units a person can hold, and the failure is silent: a thread hop or a new render path outside the scopes runs unmetered and unconfined on the server and still passes every desktop test. That is the definition of an unpredictable change outcome, [complexity](https://coupling.dev/posts/core-concepts/complexity/) rather than complication. The fail-open default turns a [modularity](https://coupling.dev/posts/core-concepts/modularity/) gap into a security and cost gap on a free-tier server.

### Cascading Changes

- A new per-user limit lands in the core crates. The per-turn storage check (#1303) added `write_gate.rs` to `tools`, with its thread-local, its `scoped` wrapper, a place in the dispatcher's nesting and a line in `in_command_scope`; the server's audio memory budget and edit size limits (#1324) added `audio_budget.rs` and `output_size.rs`. From 21 to 23 Dec, 13 commits changed these channels (among them #1153, #1225, #1234, #1251, #1272, #1303, #1316, #1324, #1325 and #1327). Since 1 Dec, 13 of the 46 commits that touched `tools` also touched `web-server`, and 4 of the 6 that touched `audio-engine` did.
- A tool that starts using a worker thread (a parallel stem or analysis path) silently drops the user's meter, gate, guard and progress sink.
- A third host (a CLI batch mode with limits, or a second server profile) must rediscover the nesting order by reading two files.

The [distance](https://coupling.dev/posts/dimensions-of-coupling/distance/) is small in repository terms (one owner, one workspace, co-deployed), but the runtime channel is hidden, so the effective cost of a change is that of a far integration: nothing at the call site tells you it exists.

### Recommended Improvement

Make the channel explicit, keep the contracts. Put one value on the context that already reaches every tool:

```rust
pub struct ToolEnv {           // one per workspace, cloned into nested dispatchers
    pub guard: Option<Arc<confine::Guard>>,
    pub write_gate: Option<Arc<dyn WriteGate>>,
    pub render_meter: Option<Arc<dyn RenderMeter>>,
    pub progress: Arc<Progress>,
    pub limits: Arc<Limits>,   // track ceiling, audio budget, ML gate
}
pub struct ToolContext<'a> { /* ... */ pub env: &'a ToolEnv }
```

- `ToolEnv::desktop()` names the allow-all case, so "no policy" is a value someone chose, not an absent scope. A server builds `ToolEnv::for_user(...)`.
- `render` and `decode` take `&ToolEnv` (or the one trait they need) as an argument, so the "two entry points" rule becomes a signature.
- Nested dispatchers (`batch_apply`, `apply_recipe`, `rederive`) receive `ctx.env`. This is exactly the argument `ToolContext::allowed_tools` already makes in its own doc comment for #238: "leaving it out is a compile error, not a hole."
- `in_command_scope` shrinks to building the `ToolEnv` once; the nesting order disappears because there is nothing left to nest.

Prior art: Go's `context` package, "Do not store Contexts inside a struct type; instead, pass a Context explicitly to each function that needs it" (https://pkg.go.dev/context). Trade-off: a wide mechanical change (every `invoke` signature already takes `ctx`, so most tools change nothing; render and decode call sites change) and one more field in tests. It is worth it because it converts a hidden, fail-open functional coupling into a typed contract at the moment hosted rules are changing fastest, and it can land in stages, one scope at a time, starting with the render meter and write gate. Two open issues already change this area, #1309 (per-user share of the audio budget) and #1340 (CPU time in editing tools), so a plan should start from where their work stands. Whether and when to build it is the owner's call.

## Issue: The frontend restates the backend's model by hand, now over two transports

**Integration**: `apps/desktop/src/lib/tauri-bridge.ts`, `lib/transport/http.ts`, `e2e/backend.ts` → Tauri commands and the app-core registry
**Severity**: Significant

### Knowledge Leakage

The window knows the Rust serde shape of every command's arguments and result. `tauri-bridge.ts` declares 73 exported types and 90 `invoke` calls by hand (the session-changing ones are in `sessionCommands.ts`); the 1,133-line fake backend says its answers are "taken from the command's own source" by reading it (`e2e/backend.ts:1-18`). This is [model coupling](https://coupling.dev/posts/dimensions-of-coupling/integration-strength/) with no generated contract: the model is shared, but only through people copying it. A command's name lives in `generate_handler!`, the registry, `web-server/src/policy.rs` (`SERVED`/`OFF`), the bridge, the fake backend, `docs/api-reference.md` and `website/lib/docs/api-data.ts`. The Rust-side name lists are guarded by tests. Four IPC tests in `src-tauri/tests` (`ml_models_ipc.rs`, `chatgpt_ipc.rs`, `save_provider_settings_ipc.rs`, `render_warnings.rs`) assert a few commands' answer shapes by hand; nothing derives the TypeScript types or checks them for the rest.

### Complexity Impact

[Distance](https://coupling.dev/posts/dimensions-of-coupling/distance/) here is the largest in the system: two languages, two processes, and since ADR 0013 a network and a browser. A changed field (an `Option` added, an enum variant renamed) compiles on both sides and fails only in the running app, or not at all in CI, because the e2e fake was written from the old source.

### Cascading Changes

- Adding a field to `TrackSummary` or a variant to `ToolView` needs edits in Rust, the bridge type, the fake backend, the API docs and the site, with only the docs' name coverage guarded.
- Serving a moved command on the web changes its error shapes (`CallError` to HTTP status), which the bridge must learn separately for `http.ts`.
- With 113 commands, and the frontend changing in 72 and the Tauri crate in 129 of the 395 code commits since 23 Oct, this is weekly work.

### Recommended Improvement

Reduce strength to a published contract generated from the Rust source. `tauri-specta` (v2, "Completely typesafe Tauri commands", listed in https://github.com/tauri-apps/awesome-tauri) generates the command table and types; `ts-rs` ("keep your types in one place", https://github.com/aleph-alpha/ts-rs) generates only the types and fits better here, because the registry, not Tauri, is now the source of truth for both transports. Derive the TS types for the registry's argument and result structs into `src/lib/generated/`, have `tauri-bridge.ts` import them, and type the fake backend's answers with the same types so a stale answer stops compiling. Trade-off: a build step and a codegen dependency (vet it per the repo's dependency rules), and a one-time migration of 73 types; in return the highest-distance integration gets a compiler-checked contract.

## Issue: What a tool is gets restated outside the tool, by name

**Integration**: tools → `tools::tiers`, `tools::confine::READ_PATH_ARGS`, `crates/tools/tests` (`READ_ONLY`, `OFF_LOCK`), `ai::tool_selection` (`SLIM_CORE_TOOLS` and synonyms), `web-server` policy, docs and marketing counts
**Severity**: Significant

### Knowledge Leakage

A tool declares its name, schema, `mutates()` and `runs_off_the_lock()` on the trait (`dispatcher.rs:54`). Everything else about it is kept elsewhere under its name as a string: its tier (`tiers.rs`), which arguments are paths (`confine.rs:24-38`), whether it is read-only or off-lock (pinned lists in `crates/tools/tests`), the words people use for it (`CUES` in `crates/ai/src/tool_selection.rs`, such as "harsh" for `de_esser`; its non-test code holds 36 tool-name literals, 30 distinct), and its count in docs, the site and marketing (the CLAUDE.md staleness sweep lists them). That is [functional coupling](https://coupling.dev/posts/dimensions-of-coupling/integration-strength/) through duplicated knowledge, some of it across crates (`ai`) and some across deployables (the website).

Some of this is deliberate and right: tiers are pinned by name so a new tool is in no tier until someone classifies it (deny by default). The finding is not the pinning; it is that the knowledge is scattered across five places, so the deny-by-default property is enforced by many scanning tests instead of by the type.

### Complexity Impact

Adding, renaming or reclassifying a tool, the most common change in the [core subdomain](https://coupling.dev/posts/dimensions-of-coupling/volatility/), means remembering about six places, each with its own guard test, and the `ai` cues with none: `SLIM_CORE_TOOLS` is checked against the registered tools (`every_core_tool_is_registered`), `CUES` is not, so a renamed tool silently loses its natural-language triggers. The many source-scanning guards (`off_lock_tools.rs`, `no_unregistered_open.rs`, `main_thread_commands.rs`, `tiers.rs`) are a signal of the same thing: knowledge that should be a type is held as text and checked by reading text.

### Cascading Changes

- Renaming `de_esser` requires the tool, `tiers.rs`, the test lists, `tool_selection.rs` synonyms, the generated tools reference and the site.
- A new path-taking tool must also be added to `READ_PATH_ARGS`, a separate list a test keeps in step with the schemas.
- `tools` is the most changed crate (135 of the 395 code commits since 23 Oct), and `ai` changed with it in 37 of its 74, so this cost recurs constantly.

### Recommended Improvement

Reduce [distance](https://coupling.dev/posts/dimensions-of-coupling/distance/) by co-locating the knowledge with the tool, and keep the review gate as a snapshot:

- Add required trait items with no default: `fn tier(&self) → Tier`, `fn path_args(&self) → PathArgs`, `fn aliases(&self) → &'static [&'static str]`. Forgetting one is a compile error, which keeps deny-by-default.
- Replace the hand lists with one generated snapshot (`tests/tool_classification.snap`) that a test compares against the registered tools. A tier change still shows up in review as a diff to that file, so the owner-approval rule for guard lists still has a single place to act.
- `ai::tool_selection` reads `aliases()` from the dispatcher it already builds instead of keeping its own synonym table.

Trade-off: touching the tool files (about 104) once, and the guard-list approval rule now applies to the snapshot file. In exchange, a tool's nature is one screen of code, and the counts in docs can be generated from the same source.

## Issue: Tool results smuggle UI cards through an in-band string protocol

**Integration**: tools (`transcribe::MARKERS`, `{"type": "spectrum" | "audition"}`) → ai (`extract_error_view`, `extract_tool_view`, `agent_loop.rs:1859-1897`) → window (`ToolView`)
**Severity**: Significant

### Knowledge Leakage

`ToolResult` is `Ok(Value) | Error(String)` (`crates/tools/src/lib.rs:89`): text and JSON for the model. When a tool needs the window to show a card, it encodes that in the text: an error that starts with a marker defined in `transcribe.rs`, or a result whose `type` is one of two magic strings. The agent loop imports `tools::tool::transcribe::{MARKERS, SpeechError}` and sniffs results to build a `ToolView`. The agent crate therefore knows the private vocabulary of individual tools, a [model coupling](https://coupling.dev/posts/dimensions-of-coupling/integration-strength/) that is implicit (no type says a result carries a view) and leaks implementation detail from one tool into the orchestration layer.

### Complexity Impact

A tool author cannot tell from `ToolResult` that wording an error a certain way changes what the user sees, and the agent's author must know which tools speak this dialect. The code already defends against the protocol's ambiguity ("a marker quoted further in, by a tool that echoes what it was given, is not the tool saying it"), which is the cost of an in-band channel.

### Cascading Changes

- `diarize` and `separate_stems` have the same kind of setup failure (a missing or damaged model) and no card. Their tests already import `transcribe::MARKERS`, only to prove they never emit one (`diarize.rs:651`, `separate_stems.rs:583`). Giving them a card needs markers in each tool, new arms in `extract_error_view`, a new `SpeechProblem` variant and a frontend case.
- Rewording a transcription error for the model can break the card without any type error.

### Recommended Improvement

Make the card an explicit part of the result contract: `ToolResult::Ok { value, view: Option<ToolView> }` and `ToolResult::Error { message, view: Option<ToolView> }`, with `ToolView` defined in `tools` (it is the tools' published language for the window) and forwarded unchanged by `ai`. The model still sees only `value`/`message`. This lowers strength from implicit model coupling to [contract coupling](https://coupling.dev/posts/dimensions-of-coupling/integration-strength/) and removes `ai`'s import of `transcribe` internals. Trade-off: a `ToolResult` shape change touches every tool's return sites once (mechanical with a constructor helper) and moves `ToolView` from `ai` to `tools`.

## Issue: `ai` co-locates the core agent policy with generic vendor plumbing

**Integration**: `ai::{agent_loop, plan_gate, approval, tool_selection, session_context, conversation}` ↔ `ai::{anthropic, chat_completions, responses, chatgpt, oauth, keychain, models}`
**Severity**: Minor

### Knowledge Leakage

ADR 0007 already did the hard part: the agent policy talks to models through the `ModelExchange` port, so the two halves of `ai` share only a [contract](https://coupling.dev/posts/dimensions-of-coupling/integration-strength/). Low strength at low distance is the [low cohesion](https://coupling.dev/posts/core-concepts/balance/) case: the core agent policy (the competitive part) shares a crate with a [generic subdomain](https://coupling.dev/posts/dimensions-of-coupling/volatility/) whose functional volatility is low but whose implementation volatility is high (wire formats, model ids, OAuth, the OS keychain).

### Complexity Impact

Not a source of cascading change today, which is why this is Minor. The cost is cognitive and in the build: the server links `ai` with `os-keychain` turned off and a `dependency_tree.rs` guard to keep `keyring` out; vendor churn (a new model generation touches `prompt.rs`, `models.rs`, `lib.rs`) recompiles and re-reviews the crate that holds the turn policy.

### Cascading Changes

- A provider's wire change and a plan-gate change land in the same crate and the same review surface.
- The keychain's process-wide `SETTINGS_DIR`/`STORE` (ADR 0013 §1) lives next to code the server must use, so it is held off by a feature flag and a grep test rather than by the dependency graph.

### Recommended Improvement

When next touching this area, not before: split `ai` into `llm` (codecs, providers, models catalogue, OAuth, ChatGPT session) and `agent` (turn, plan gate, approval, tool selection, session context), with the `ModelExchange` port as the seam, and move `keychain::os` behind `app-core`'s `SecretStore` in the desktop crate. Trade-off: one more crate and a churn of imports, for a dependency graph that states what a feature flag and a test state today. Accept the current shape until a second consumer of `llm` alone (the CLI or a server-side summariser) appears.

## Balanced areas worth keeping

- `audio-decoder::decode_file_with_room` takes a `room: FnMut(u64) → bool` callback ("may I hold N more bytes?"): the decoder knows nothing about servers, budgets or users. This is the shape the first issue recommends for the rest.
- `session`'s `LiveStore` type gate and the `raw-open` feature turn a lock-ordering rule into a type.
- `app-core`'s `Host` and `SecretStore` give two hosts one contract; `secrets_only_through_secret_store.rs` checks it.
- `tools → session` is strong [model coupling](https://coupling.dev/posts/dimensions-of-coupling/integration-strength/), and correctly so: both are the core, one owner, one workspace, co-deployed. Do not split them.
- The app-core registry migration (82 bodies moved, 31 `NotMoved`) is temporary [lifecycle coupling](https://coupling.dev/posts/dimensions-of-coupling/distance/) between `src-tauri`, `app-core` and `web-server` (since 23 Oct, `app-core` changed with `src-tauri` in 29 and with `web-server` in 20 of its 43 commits); ADR 0012 already plans its end.

## Evidence and confidence

Every claim above was re-checked against the code at `af3fcea` on 23 Dec, after the first draft.

- Certain (read in the code): the `ToolContext` fields; the five thread-local scopes, the three process-wide settings and their file locations; the dispatcher's five-scope nesting and the three that `in_command_scope` restates; `ToolResult`'s shape, the transcription markers and the agent's parsing of them; the 73 hand-written TypeScript types, 90 bridge `invoke` calls and 113 Tauri commands; the registry's 82 moved and 31 `NotMoved` commands; which tool lists are and are not tested against the registered tools.
- Certain (from git history fetched back to 23 Oct): the commit counts and co-change figures. They count squash-merged PRs, so one commit is one PR.
- Corrected from the first draft: it counted seven per-thread channels (two of those thread-locals are a test hook and the render permit's own counter, not policy), gave co-change rates from a shallow clone of two days of history, counted 166 tool-name strings in `tool_selection.rs` (that included its tests) and said no TypeScript shape was tested (four IPC tests check some by hand).
- Not shown: that a thread hop would drop the scopes in practice. No current code path was found where this happens, so it is a latent design risk, not an observed bug.

---

_This analysis was performed using the [Balanced Coupling](https://coupling.dev) model by [Vlad Khononov](https://vladikk.com)._
