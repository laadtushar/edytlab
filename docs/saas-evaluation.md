# Running edytlab as a browser-based SaaS — evaluation

> **Status:** evaluation for [#389](https://github.com/laadtushar/edytlab/issues/389). Claims about the code are pinned to main at `e75f094`, 2026-10-10, except the transport-seam, lock-scope and disk-layout rows, the `AppHandle` line count in §4(a) and phase 0, which were re-checked against `5ea376b` on 2026-10-11 (#479, #487, #489, #505 and #521 landed in between); the transport-seam and direct-Tauri-calls rows and the `AppHandle` count were checked again against `d7fe4d5` (v0.6.0) on 2026-10-16, and those rows, the `AppHandle` count, the `ToolContext` count in §1 and the concurrent-writers row in §7 against `0bc50ce` (v0.7.0) on 2026-10-22. The phase 0 results in [§8](#phase-0-results) were measured against `f7cf80e` on 2026-12-20. Nothing in this document is built, and none of it changes what the desktop app or the site says. The decisions that belong to the owner are collected in [§10](#10-decisions-needed-from-the-owner).

#389 asks whether edytlab can run as a browser-based SaaS and what it would take. This document answers with what the code says today, what each way of doing it costs, what a hosted version would have to give up, and an order of work.

## Verdict

- **Feasible.** The frontend already reaches the backend through one file, the Rust crates already run without Tauri (`apps/cli` is a headless host), and renders are deterministic.
- **Recommended path: A, growing into C.** A server runs the Rust core behind HTTP and SSE with the same React UI ([§3](#3-options-compared)). A browser-side preview renderer is added later if latency demands it.
- **The first step is shared by every option except D:** move command bodies into a crate with no Tauri types, and put a `Transport` interface behind `apps/desktop/src/lib/tauri-bridge.ts` ([§4](#4-recommended-architecture-a-then-c)).
- **The hard parts are two.** `AppState` is one user's state and has to become one workspace per user and project ([§1](#1-what-ties-edytlab-to-the-desktop-today)). And a hosted mode cannot keep the local-first promise, so it has to be a separate, honestly named product surface ([§6](#6-privacy-and-local-first)).
- **The safety work comes before any other user's input reaches a server:** close remote code execution (MCP stdio), server-side request forgery (base URLs, remote MCP) and path escape ([§7](#7-security-risks-of-hosting)).

## How to read the numbers

- A figure with a source (a path or an issue) is something the repository states or that was measured there.
- A figure marked **estimate** is arithmetic on stated inputs, or comes from the issue's table and was not re-derived here.
- Third-party facts and prices are as researched on 2026-10-07 in #389, and are not re-checked here. **Verify before deciding.**
- Anything not checked is listed in [§9](#9-unverified).

---

## 1. What ties edytlab to the desktop today

| Concern | Where | Consequence on the web |
|---|---|---|
| **Transport seam** | 115 commands in `generate_handler!` (`apps/desktop/src-tauri/src/lib.rs`), all defined in `commands/` (21 files, 6,700 lines; the largest, `recording.rs`, has 1,746), each a plain `#[tauri::command]`: 101 are `async fn` and 14 are plain `fn`, which Tauri runs on the main thread (`src-tauri/tests/main_thread_commands.rs` checks that none of the 14 waits on a lock a tool holds). It was 88 at `e75f094`: `get_head_trail`, `save_head_trail`, `get_keychain_persistence` and `get_render_warnings` are new (and `ml_runtime_status` and `end_compare` since, for 94, then the speech model's `ml_model_status`, `download_ml_model`, `cancel_ml_model_download` and `remove_ml_model`, for 98, then the ChatGPT sign-in's `chatgpt_status`, `chatgpt_sign_in`, `chatgpt_cancel_sign_in`, `chatgpt_sign_out`, `chatgpt_forget_registration` and `chatgpt_take_pending_message`, for 104, then the window's one way to ChatGPT's usage page, `open_chatgpt_usage`, for 105, then the recording latency's `get_recording_latency` and `calibrate_recording_latency`, for 107, then its own Cancel, `cancel_recording_latency`, for 108, then Settings' read of the bundled licence notices, `third_party_notices`, for 109, then the punch-in's `punch_record` and its own Cancel, `cancel_punch_record`, and the typed delay's `set_recording_latency`, for 112, then the opt-in crash reports' `get_crash_reports`, `set_crash_reports` and `report_webview_error`, for 115, then ADR 0005's `save_provider_settings`, which replaced the seven per-field commands `set_api_key`, `set_api_key_for`, `set_base_url_for`, `set_effort_for`, `set_active_provider`, `set_active_model` and `clear_api_key`, for 109, then the timeline lanes' outline, `get_lane_peaks`, for 110, then the mix player's `media_server_url`, for 111, then the offer of a take a crash cut off, `interrupted_takes` and `resolve_interrupted_take`, for 113, then the chat's Stop, `stop_chat_turn`, for 114, then the timed recording's own Cancel, `cancel_timer_record`, for 115), and #489 and #505 turned every `#[tauri::command(async)]` into an `async fn` that does its lock waiting on the blocking pool. The frontend reaches them only through `apps/desktop/src/lib/tauri-bridge.ts`, which uses `invoke`, plus `listen` for the `agent://*` events (`crates/app-core/src/events.rs`), `tool-progress` (emitted from `lib.rs`), `marker-changed` (emitted from `commands/markers.rs`) and `ml-model-progress` (emitted from `commands/ml.rs`) and `chatgpt://status` (emitted from `lib.rs`, from the ChatGPT handle's notifier). | An HTTP transport replaces `invoke` and `listen`. The bridge's typed functions do not change. |
| **Direct Tauri calls outside the bridge** | Eight imports in five files. `convertFileSrc` in `components/Timeline.tsx` (each track's lane audio, and the mix) and `components/AuditionPlayer.tsx`. The `open` dialog and `getCurrentWebview().onDragDropEvent` in `lib/file-open.ts`. `listen("menu://open-file")` and the `save()` dialog (Export Selection) in `App.tsx`. `isTauri` and the dialog plugin's `confirm` in `lib/confirmAction.ts`, which the Delete buttons for agent profiles, skills and MCP servers in Settings await (#545), with `window.confirm` outside Tauri. | **Done in phase 2:** all of these, and the bridge's own `invoke` and `listen`, now go through `apps/desktop/src/lib/transport` (`fileUrl` replaces `convertFileSrc`; `isNative`, `openDialog`, `saveDialog`, `confirm` and `onFileDrop` cover the rest), and only `lib/transport/tauri.ts` imports `@tauri-apps`. Before that, these were the only `@tauri-apps` imports outside the bridge, so they are the places in the UI the port has to touch. Each needs an equivalent: a file URL, an upload, a download, an in-page "open" action in place of the native menu. `confirmAction` already falls back to the browser's own dialog. |
| **Process-wide, single-user state** | `crates/app-core/src/state.rs` `AppState` holds one of each: agent (a `tokio` mutex held across a whole turn), store (a `LiveStore`, which only `session`'s registry of every store still alive, by folder identity, makes, so a second open of a folder finds the one a running turn holds, #534, #566), engine, dispatcher, project directory, API key and active provider, plan gate, selection, clipboard, memory, skills, agent profiles and the MCP registry. Recording has its own `RecorderState`. | One process serves one user. A server needs one `Workspace` per user and project, looked up per request. |
| **Process globals in `tools`** | `crates/tools/src/progress.rs`: `static SINK: OnceLock` and `static CANCELLED: AtomicBool`. The module's own comment says cancellation is process-wide because "there is one user and one foreground batch". | On a shared server every tenant would receive every tenant's progress events, and one tenant's cancel would stop another's `batch_apply`. |
| **Lock scope** | `crates/ai/src/agent_loop.rs` ("Dispatch under a single lock acquisition") held the dispatcher, store, engine and clipboard guards for the whole of a tool call (the engine lock is gone since ADR 0011: renders take a `RenderPermit`). Making the commands async (step 1 of #421) landed, and so did releasing the lock during DSP (step 2, #487): a tool that returns `true` from `Tool::runs_off_the_lock` runs on a staged store handle with no lock held and commits only if the head has not moved, otherwise it is re-run on the new head. The default is `false`, and `crates/tools/tests/off_lock_tools.rs` pins the list, so tools that are not on it still hold the guards. | With one shared dispatcher and store, every tenant's tool that is not on that list still runs one at a time. Per-workspace state removes the cross-tenant effect. |
| **Disk layout** | A project is a directory. `crates/session/src/store.rs` writes `.audiograph/` with `nodes/` sharded by id, a `head` file, and beside them `derived/`, `clipboard/` and `previews/` (the last owned by `crates/tools/src/preview_cache.rs`). `.audiograph/view.json` records where you were, `.audiograph/trail.json` the path the user took to the head (#521), and `project.json` sits beside `.audiograph/` (`crates/app-core/src/project.rs`). The store states a single-writer assumption. Global state lives in `~/.edytlab/`: `memory.md`, `skills/`, `agents/`, `mcp.json`, `recents.json` (`crates/app-core/src/project.rs`), `settings.json` (Plan first, `crates/app-core/src/settings.rs`). A default project lives in the app data dir (`lib.rs` setup). | Everything is a path on a local filesystem, read through `std::fs`. There is no storage abstraction. Object storage therefore needs a local working copy anyway ([§4](#4-recommended-architecture-a-then-c)). The global directory has to become per tenant. |
| **Absolute paths everywhere** | Commands: `open_project`, `batch_load`, `save_project_as`, `forget_recent_project` and `render_range` (`out_path`). `render_preview` and `prepare_compare` return paths that the frontend feeds to `convertFileSrc`. Agent tools that take paths: `load`, `render_final`, `export_multiple`, `export_recipe`, `apply_recipe`, `batch_apply`, `analyze_track`, `punch_in` (`take_path`), `transcribe` and `diarize` (an optional `path`) and `separate_stems` (`docs/tools-reference.md`). | The model chooses those tool arguments, so path confinement is a prompt-injection boundary and not only an API one ([§7](#7-security-risks-of-hosting)). Paths in results need to become opaque ids or signed URLs. |
| **Keys** | The OS keychain through `keyring` (`crates/ai/src/keychain.rs`). Every secret (`<provider>_api_key`, `chatgpt_refresh_token`) is an entry of one item, `secrets`; `<provider>_model`, `<provider>_base_url`, `<provider>_effort` and `active_provider` are not secrets and are in `provider-settings.json` in the app config folder (#734). MCP server `env` values can reference keychain slots as `<keychain:slot>` (`crates/mcp/src/config.rs`). On Linux the store is the Secret Service (GNOME Keyring, KWallet or KeePassXC), which survives a reboot. With none running, the app falls back to the kernel keyring for the current boot only and says so (#394). | A hosted mode needs its own key store ([§6](#6-privacy-and-local-first)). |
| **Native or unsafe on a server** | `crates/recorder` uses `cpal` for microphone capture. Since #466 it is the only crate that does. `ort` is built with `load-dynamic` in the four `ml-*` crates; Whisper (`transcribe`, #384), the speaker pipeline (`diarize`, #831) and Demucs (`separate_stems`, #385) run their inference. MCP stdio spawns any `command` with `args` and `env` from `mcp.json` (`crates/mcp/src/transport.rs`). `install_plugin` downloads a `github:` repository's `main` branch and copies its skills and agent profiles into `~/.edytlab/`; MCP servers it declares are registered disabled (`register_plugin_mcp_servers`). `save_provider_settings` accepts any `http://` or `https://` base URL with a host and sends that provider's traffic, key included, there. The MCP HTTP transport (`crates/mcp/src/http.rs`) posts to a configured URL. | Stdio MCP is remote code execution on a shared host. Base URLs and remote MCP are server-side request forgery. Recording cannot use the server's microphone. The ML crates add a native dependency (the ONNX Runtime) and a downloaded model for features that run on the user's computer; stem separation does not work yet. |

Two points the table does not make:

- `ToolContext` is built by struct literal at a large number of sites (`progress.rs` says 112 when written; a search for `ToolContext {` finds about 200 today, tests included). Putting per-workspace progress on it is a wide, mechanical diff. [§4(b)](#4-recommended-architecture-a-then-c) gives an alternative.
- Playback is not on this list. Since #466 removed the native playback path (`crates/audio-io` and `play_state`), all playback is WaveSurfer on an HTML media element in the webview, so there is no native audio output to replace.

## 2. What already favours a web version

- **One seam, already proven.** `apps/desktop/e2e/harness.ts` runs the unmodified production frontend in plain Chromium with `mockIPC`, and replaces `convertFileSrc`. `apps/desktop/e2e/vite.config.ts` serves audio at `FILE_ROUTE` (`e2e/routes.ts`) the way Tauri's asset protocol does: confined to a root (403 outside it), single byte ranges, 416 for unsatisfiable ranges, and Tauri's 1000 KiB cap per reply. That is a working prototype of web audio serving, and its confinement rule is the one the real route needs.
- **The agent stack already runs without Tauri.** `apps/cli` (`edytlab-cli`) wires `ai::Agent`, `tools::ToolDispatcher` and `session::Store` and runs a turn headless, with the key taken from a flag or the environment and never the keychain. `Agent::turn` reports through `on_event`, an `FnMut(AgentEvent)` sink (`crates/ai/src/agent_loop.rs`), which maps directly onto an SSE stream. What is missing is the layer between the crates and Tauri: `commands/` and `AppState`.
- **Deterministic renders.** `crates/audio-engine/src/render.rs` ("Determinism invariant") fixes sample, track and effect order, with no parallel reductions. `NodeId` is a blake3 hash of the session state, so previews are cacheable by node id and re-derivable byte for byte (`crates/tools/src/preview_cache.rs`). On a server, previews belong on ephemeral disk, not in object storage: a lost entry is recomputed. The same property would let a future browser renderer be tested against the server one, if bit-identity holds across targets ([§9](#9-unverified)).
- **A graph that suits object storage.** Nodes are immutable and content-addressed, and written before `head` moves (`crates/session/src/store.rs`). Only `head` (and the small `view.json`, `trail.json` and `project.json`, which the app tolerates losing or finding corrupt) is mutable, so it needs a conditional write (compare-and-swap) or a lease, not a distributed lock.
- **Playback is already in the webview**, so a browser needs no new audio path, only a URL the media element can fetch with range requests.
- **LLM traffic is text.** Every provider sits behind the `LlmProvider` trait (`crates/ai/src/provider.rs`), and requests carry messages and tool results, never audio.
- **WASM candidates:** `crates/audio-dsp` and `crates/audio-time` build for `wasm32-unknown-unknown` unchanged, and the decoders, encoders and renderer build after three small changes ([phase 0 results](#phase-0-results)).

## 3. Options compared

The table is the issue's, kept as written. Efforts, monthly costs (about 100 users, LLM tokens excluded) and risks are **estimates from 2026-10-07 that this document does not re-derive.**

| Option | Effort | ~Monthly | UX | Biggest risk |
|---|---|---|---|---|
| **A.** Rust core behind axum HTTP/SSE, same React UI | 4–8 wk | $50–300 | High | Multi-tenant refactor of `AppState`; DSP CPU on the server |
| **B.** Full WASM in the browser (OPFS storage, onnxruntime-web/WebGPU) | 8–16+ wk | $0–50 | Medium–high | Unverified crate ports (encoders), Safari OPFS eviction, model download size |
| **C.** Hybrid: UI and WASM preview in the browser; storage, agent/LLM proxy and GPU ML on a server | 6–12 wk | $50–500 | High | Two runtimes to keep in sync; GPU cold starts |
| **D.** Stream the desktop app (AppStream, Kasm) | 1–2 wk | $10–200 per concurrent user | Low | Latency and audio round trip; cost per seat |

**A — server-side core.**
- *Changes:* the core crate, the frontend `Transport`, an axum server, tenancy, object storage, auth and a key store ([§4](#4-recommended-architecture-a-then-c)).
- *Stays:* every crate under `crates/`, the React components, and the render and graph semantics.
- *Privacy:* audio, edits and chat live on our infrastructure. The local-first promise does not hold for this mode ([§6](#6-privacy-and-local-first)).
- *Unverified:* DSP throughput per core in a release build ([§9](#9-unverified)).

**B — everything in the browser.** Closest to today's promise, but the most work, because compiling the crates is the small part:
- The render path, the decoder and `Store` read and write through `std::fs` and `std::path` (for example `hound` file readers in the streaming mix, and the O(N) node directory scan in `Store::list_nodes`). The browser has no such filesystem, so B needs a storage layer under all of them (OPFS behind a virtual filesystem, or a storage trait added through the crates).
- `crates/tools` depends on `ml-demucs`, `ml-diarize`, `ml-pipeline` and `ml-whisper`, which use `ort` with `load-dynamic`. That must be put behind a feature before a WASM build, and the ONNX Runtime and the models are native and downloaded, not part of a WASM build (Demucs, Whisper and the speaker pipeline run their inference today, on models the user downloads or, for the stem model, supplies).
- The agent loop uses `tokio` with `rt-multi-thread` and `reqwest` (`crates/ai/Cargo.toml`), so running it in the browser means a WASM port or a TypeScript rewrite.
- Keys live in the browser, with weaker protection than an OS keychain.
- The decoders and encoders (`symphonia`, `hound`, `flac-codec`, `rusty_mp3`, `rusty-opus`) and `rubato` pass `cargo check` for `wasm32` once three blockers are dealt with; linking and running them there is untested ([phase 0 results](#phase-0-results)).
- *Privacy:* audio stays on the device. The LLM is still remote, so the chat and tool results leave, as on desktop.

**C — hybrid.** A browser renderer gives instant scrubbing and preview; the server owns storage, the agent and, later, GPU work.
- *Cost:* B's WASM work for the render path only, on top of A. Two renderers must agree. The determinism tests are the tripwire, but bit-identity across native and WASM is a hypothesis ([§9](#9-unverified)).
- *Privacy:* same as A.

**D — stream the desktop app.** Fastest to try, since the app already builds for Linux (`deb` and `appimage` bundle targets), but it is a remote desktop, not a web product.
- Latency on seeking and scrubbing, and an audio round trip, are inherent. Cost scales with concurrent seats, not users.
- A streamed container has no Secret Service unless one runs inside it, so the app falls back to the session-only kernel keyring (#394) and every fresh session starts without a key unless one is injected.
- Audio sits on the server, as in A.
- It is a way to test demand cheaply, not a basis for the product. This is a judgment, not a measurement.

**Sub-option: browser-side LLM calls.** Under A or C, the browser, not the server, could call the LLM provider.
- *Gain:* the key never reaches the server, and a user's local Ollama can be reached if its CORS settings allow the page's origin. That keeps the "no cloud, no key" path that a server-side agent removes ([§6](#6-privacy-and-local-first)).
- *Cost:* the `crates/ai` agent loop has to run in the browser (a WASM port or a TypeScript rewrite), and the tools it calls are on the server, so each tool call is a round trip.
- *Unverified:* browser CORS support for each provider ([§9](#9-unverified)).

## 4. Recommended architecture (A, then C)

```
┌──────────────────────────────────────────────────────────────────────────┐
│ BROWSER   the existing React app, components unchanged                   │
│   lib/tauri-bridge.ts ──► Transport { invoke, listen, fileUrl }          │
│        TauriTransport (desktop)  ·  HttpTransport (fetch + EventSource)  │
│   <input type=file> / drag-drop ──► upload      export ──► download      │
│   WaveSurfer ◄── <audio src = fileUrl(...)>   (byte-range requests)      │
└────────────────────────────────┬─────────────────────────────────────────┘
                                 │ HTTPS   POST /rpc/:command
                                 │         GET  /events   (SSE)
                                 │         GET  /files/...  (Range)
┌────────────────────────────────▼─────────────────────────────────────────┐
│ API SERVER   axum, in one long-lived container                           │
│   auth ─► tenant ─► Workspace (one per user and project)                 │
│   core crate: command bodies · ToolDispatcher · Agent · Store · render    │
│   Host trait: events · file URLs · KeyStore · tenant root                │
└───────┬─────────────────────────┬────────────────────────┬───────────────┘
        │                         │                        │
┌───────▼──────────┐   ┌──────────▼───────────┐   ┌────────▼───────────────┐
│ local volume     │   │ object storage       │   │ LLM providers          │
│ working copy,    │◄─►│ (R2 / S3)            │   │ Anthropic · OpenRouter │
│ preview cache    │   │ sources, derived,    │   │ OpenAI · Groq · Gemini │
│ (ephemeral)      │   │ nodes, head (CAS)    │   │ text only              │
└──────────────────┘   └──────────────────────┘   └────────────────────────┘
                                                  GPU workers: later (C)
```

Compare [architecture.md §1](./architecture.md#1-high-level-architecture): the application layer is the part that changes; the crates below it are reused.

**(a) A core crate.** Move command bodies out of `commands/` into a crate with no Tauri types. The `#[tauri::command]` functions become thin shims over it. (Avoid the name `core`: it is the name of one of Rust's own crates.)
- `Workspace` is today's `AppState` minus whatever is process-wide.
- A `Host` trait replaces what the commands take from Tauri. `AppHandle::emit` becomes an event sink. `allow_assets_in_dir` and `allow_asset_file` (the asset-scope grants in `commands/project.rs`) become signed URL issuance. The keychain becomes a `KeyStore`. Path resolution, today `edytlab_home()` and absolute paths, becomes a tenant root. About 42 lines of `commands/` mention `AppHandle` or `emit(`, so the surface is small.
- `crates/app-core/src/project.rs` already takes `home` as a parameter in functions such as `recents_path`, so some of this is parametrised.
- Tests that read `commands/` as text have to move with the bodies. `src-tauri/tests/main_thread_commands.rs` scans `#[tauri::command]` bodies, and the free functions and `impl` methods in `src/` they call, for lock use; after the move it would see only shims and pass vacuously unless it is retargeted. The e2e fake backend (`e2e/backend.ts`) answers "from the Rust source" and cites the `commands/` files by name.

**(b) Progress and cancel become per workspace.** Two ways to do it. The second was chosen (ADR 0013 §9 PR 2): `tools::progress::Progress` and `scoped`, entered by a dispatcher given one with `ToolDispatcher::set_progress`; every reporting tool reports from its calling thread, and `crates/tools/tests/progress_scopes.rs` keeps it so.
- Put a reporter and a cancel flag on `ToolContext`. This is explicit, but touches the many construction sites, so a constructor would have to come first.
- Keep `progress::report` and `progress::cancelled` as the tool-facing API, but resolve the sink and flag from a scope the dispatcher sets around each `invoke`, instead of from process statics. This keeps tool code unchanged. It is sound only while tools report from the thread that called them, which has to be checked for `batch_apply`.

**(c) The dispatcher and its lock.** `ToolDispatcher::invoke` takes `&self`, while MCP tools are registered and unregistered at run time, which needs `&mut` (`register`, `unregister_prefix`, called from `mcp_tool.rs`). The built-in tool set could be shared read-only across tenants, with each workspace holding only its own MCP additions, or each workspace could build its own dispatcher. Building one compiles the tools' schema validators, and its cost has not been measured. Narrowing the store lock during DSP (#421 step 2) is independent of this and needed either way.

**(d) Frontend `Transport`.** An interface with `invoke`, `listen` and `fileUrl`, with Tauri and HTTP implementations, selected at build or boot.
- The eight direct imports from [§1](#1-what-ties-edytlab-to-the-desktop-today) (in five files) move behind it. `fileUrl` replaces `convertFileSrc`.
- Open becomes `<input type=file>` and browser drag-drop, followed by an upload. Save and export become a download. The native menu action becomes an in-page control.
- The e2e harness already shows the frontend runs on a page that is not a Tauri webview, and it applies the app's shipped CSP (`shippedCsp()` in `e2e/vite.config.ts`). A hosted page needs its own CSP and headers.

**(e) Server routes.**
- `POST /rpc/:command` mirrors `invoke` one to one, so each bridge function keeps its name, arguments and result.
- Each workspace has an SSE stream for the `agent://*` events, `tool-progress` and `marker-changed`.
- A range-capable file route behaves like `FILE_ROUTE`, with confinement to the tenant's files.
- Uploads are presigned and go straight to object storage.

**(f) Hosting needs a long-lived container.** An agent turn streams for as long as the model and tools take, and the plan gate parks a turn until the user answers: `crates/ai/src/approval.rs` waits up to five minutes (`ANSWER_TIMEOUT`). Function platforms with short time limits are a poor fit. The static frontend can be hosted anywhere.

**Storage.** Because the engine, decoder and tools read paths, a project must be on a local filesystem while it is open. The simplest design that works is a working copy on a local volume, hydrated from object storage on open and written back as nodes and audio are created, with `head` updated last by a conditional write. This matches the store's own ordering: node file first, `head` second, so a crash leaves an orphan node, never a dangling head. The alternative, a storage trait through `session`, `audio-engine` and `tools`, is a larger change and is not needed to ship A.

## 5. Cost model

Formulas with stated inputs. Totals are left to the owner once the unmeasured inputs exist.

**Storage per project** = sources + `derived/` + `previews/`.
- Each destructive edit writes new audio under `derived/`, named by a content hash and written as a 16-bit PCM WAV (`crates/tools/src/tool/util.rs`, `crates/audio-engine/src/encode.rs`), so the directory grows with edit count (`crates/session/src/relocate.rs`).
- A five-minute stereo 48 kHz preview is about 55 MB (`preview_cache.rs`). A derived file of the same length and format is the same size. A source can be larger or smaller, depending on its format (estimate).
- The preview cache is capped at 1 GiB per project (`DEFAULT_CAP_BYTES`). On a server, lower it with `EDYTLAB_PREVIEW_CACHE_BYTES` and keep it on ephemeral disk.
- *Illustration, all inputs assumed:* 10 sources and 20 derived files per project at 55 MB each is about 1.65 GB. Three projects for each of 100 users is about 500 GB. At the issue's R2 figure of about $15 per TB-month (verify), that is about $7 a month. Storage is not where the money goes.

**CPU.** Rendering is single-threaded on purpose (`crates/audio-engine/src/render.rs`), so one render holds one core for its duration.
- The only timing measured so far is a time-stretch of 32 s of stereo taking about 10 s in a debug build (#421).
- Release-build timings are unmeasured, and so is the number of concurrent renders a core can sustain. That figure sets the instance size, and so most of the compute line in the table above. It is the first thing [Phase 0](#8-phased-milestones) measures.

**LLM.** Per-turn cost = the sum over requests of (input tokens × input price + output tokens × output price).
- The first request is about 15,000 tokens before the user has said anything (#395). Only the total was measured; the split between system prompt and tool schemas is not known.
- Every tool round trip resends the context. A turn may make 20 tool calls (`MAX_TOOL_CALLS_PER_TURN`, [architecture.md "Tool budget"](./architecture.md#tool-budget)). A turn that uses the whole budget is therefore on the order of twenty requests, each carrying the full context, plus the one-shot classifier and plan requests when they run. A step can carry several calls, so the real number is usually lower.
- For Anthropic, the agent loop already marks the system prompt and the tool list cacheable (`cache_control: ephemeral`, `crates/ai/src/agent_loop.rs`), so a repeated prefix may bill at a cached rate. That is the provider's rule and its effect was not measured here. The other providers were not checked.
- With bring-your-own keys, this cost is not on our bill. Managed keys need metering and quotas, and the issue notes that Stripe's token billing is in private preview (verify). Do not hard-code model prices in code or docs; read the provider's pricing page at decision time.

**Egress.** Every head change can stream a full preview mix to the browser, so egress scales with editing activity. The issue records that R2 has no egress fees (verify); on other object stores egress is billed and belongs in the model.

**Always-on container.** An agent turn may last minutes, so a container serving many users is up whenever any user is. Its size follows from the CPU line, which is unmeasured.

## 6. Privacy and local-first

Today's promises, quoted exactly:

- [architecture.md, Design Invariants](./architecture.md#design-invariants): "Audio bytes never leave the machine" and "API keys never touch edytlab servers".
- `README.md` (Key features): "**Local-first.** Audio never leaves your machine unless you export."
- `website/app/privacy/page.tsx`: the app "has no server of ours behind it", and "There are no “cloud projects” and there is no server-side processing."
- `website/app/use-cases/local-ai-audio-editor/page.tsx`, the what-stays-local table: audio files go "Nowhere. Decoded, processed and rendered locally."

What follows from that, plainly:

- Under A, C and D, **those statements are false for the hosted mode.** Audio, the edit graph and the chat are on our infrastructure.
- B keeps audio on the device (OPFS), but the LLM is still a remote service, as on desktop.
- So a hosted mode has to be **a separate, clearly named product surface** with its own privacy policy, terms and data processing agreement. The desktop copy stays true for the desktop app.
- Site, README and privacy copy change only when a hosted mode ships. **This document changes none of them, and no automated guard covers the claim, so reviewers must.**

**What a hosted mode would hold:**

- Audio: sources, derived files and previews.
- The edit graph, including labels and markers.
- Chat and tool results. These go to the LLM provider as they do today.
- `memory.md`, skills and agent profiles, per user.
- Stored bring-your-own keys. This is a **new liability**: encrypt each with an envelope scheme under a managed key service, never log them, and never return them to the browser.
- Transcripts (#384). They are personal data and reach the LLM in tool results (`transcribe` returns a bounded listing of the words; the audio stays on the machine).

**The "no cloud, no key" path.** With a server-side agent, Ollama's local path goes away, because the server cannot reach a user's `localhost`. It survives only if LLM calls move to the browser ([§3](#3-options-compared)).

**GDPR** (a list of questions for a lawyer, not legal advice):

- Voice recordings are personal data. Speaker identification (#168) may count as biometric data under Article 9, which needs a legal review before it is offered in a hosted mode.
- Retention and deletion must reach object storage, local volumes and backups.
- Data processing agreements are needed with the storage, LLM and GPU sub-processors, and the region has to be pinned.
- Data export is cheap: a project is already a portable directory, and `save_project_as` already copies one.

## 7. Security risks of hosting

| Risk | Today's code | Mitigation |
|---|---|---|
| **Remote code execution through MCP stdio** | `McpServerConfig::Stdio { command, args, env }` is spawned as a child process (`crates/mcp/src/transport.rs`). Enabled servers start at launch. A plugin's MCP servers are registered disabled (`register_plugin_mcp_servers`), so installing is not running, but enabling is one action. | Reject stdio configs in hosted mode and accept only remote (URL) servers. If stdio is ever wanted, run each server in a per-tenant sandbox (Firecracker or E2B-style) with no network by default. |
| **Server-side request forgery** | `save_provider_settings` accepts any `http://` or `https://` base URL with a host and saves it. The agent then sends requests, and the provider key, to that URL. The MCP HTTP transport posts to a configured URL. `probe_provider_for` does the same for a "test" button. | In hosted mode, fix provider base URLs by provider id and allow no override. Resolve DNS and block private, loopback and link-local ranges (including cloud metadata addresses), on redirects too. Restrict egress at the network. Never allow a base-URL override on a managed key. |
| **Path escape** | Commands and tools take absolute paths from the client or the model ([§1](#1-what-ties-edytlab-to-the-desktop-today)). `open_project` checks only that a path is absolute. `install_plugin` accepts `local:` paths. | Every path goes through one tenant-root resolver: canonicalise, refuse `..` and symlinks that leave the root, refuse absolute paths. Uploads land in a sources area and exports in an exports area. Tool results carry opaque ids, not server paths. Test with a user A / user B case. |
| **Prompt injection into tool calls** | The model chooses tool arguments and sees file names, tool results, `memory.md`, skills and MCP output. Anything it reads can steer a later call. `Tool::mutates()` and Plan first gate edits, not reads. | Treat confinement as the boundary and prompt hygiene as a mitigation only. Keep Plan first available. Allow-list remote MCP servers. |
| **Untrusted uploads into decoders** | `symphonia`, `hound`, `flac-codec` and `rusty_mp3` parse uploaded bytes in the API process. They are Rust, but a header can still claim an enormous length or channel count. | Cap size, duration, channels and sample rate from the header before decoding. Rate-limit uploads. Run decoding in a resource-limited, sandboxed worker with a timeout. |
| **Resource exhaustion** | A render holds a core. The preview cache defaults to 1 GiB per project. A turn can wait five minutes on the plan gate while holding the agent lock. The tool budget bounds calls per turn, not CPU time. | One active turn per user. A job queue with per-tenant CPU-time and storage quotas. A lower preview cache cap. Cancel scoped to the workspace. |
| **Cross-tenant leakage** | `progress.rs` globals ([§1](#1-what-ties-edytlab-to-the-desktop-today)). Any other process-wide state added later has the same property. | Per-workspace progress and cancel ([§4(b)](#4-recommended-architecture-a-then-c)). A test that runs two workspaces at once and asserts neither sees the other's events. |
| **Concurrent writers** | `Store` assumes a single writer (`crates/session/src/store.rs`). Inside one process the registry of live stores (`crates/session/src/live.rs`, #566) hands every shared open of a folder, told apart by its identity and not its path, the one live store; nothing covers a second process. Two browser tabs on one project would create two workspaces. | One active workspace per project through a lease. A second tab reads, or takes over explicitly. A conditional write on `head` in object storage as a backstop. |
| **Stored provider keys** | Today the OS keychain. | Envelope encryption under a managed key service, scoped decryption, no logging, rotation. Prefer browser-held keys if the sub-option in [§3](#3-options-compared) is chosen. |
| **New web surface** | None today, since IPC is in-process. | Authentication on every route, CSRF protection, a closed CORS policy, per-user rate limits, request size limits. |

## 8. Phased milestones

Each phase is its own PR series. This keeps the issue's seven phases in order, adds a measurement phase before them and an optional phase for option C after them. The unsafe capabilities (phase 5) are closed before anything is hosted (phase 6).

**0. Measure and de-risk (no hosting).** Done; the numbers are in [Phase 0 results](#phase-0-results).
- ~~Time release-build renders and time-stretches per minute of audio on a candidate instance type.~~
- ~~Split the first request's tokens into system prompt and tool schemas (#395).~~ Done in #479: `crates/ai/tests/request_size.rs` prints the parts (bytes, not tokens), and Ollama is now sent a slim tool set.
- ~~Run `cargo check --target wasm32-unknown-unknown` for `audio-dsp` and `audio-time`, then for the decoder and encoder crates, to settle B against C.~~
- ~~Land step 2 of #421 (lock scope).~~ Done in #487. #388 is done (#466).
- *Exit:* the numbers are written into this document.

### Phase 0 results

The stretch, shift and `wasm32` results were measured on 2026-12-20 against `f7cf80e`, Rust 1.90, on a four-core Intel Xeon at 2.1 GHz (Linux). The render times are from 2026-11-02 (#960).

**CPU per minute of audio, release build, one thread.** Render times come from the four-CPU Linux runs in [`docs/specs/render-concurrency-721.md`](specs/render-concurrency-721.md) (#960, one worker); stretch and shift times from `crates/audio-time/tests/throughput_measure.rs` (60 s of 48 kHz stereo, fastest of three).

| Operation | Seconds per minute of audio |
|---|---:|
| Render, 1 stereo track with a limiter (600 s) | 0.09 |
| Render, 30 tracks at mixed rates (180 s) | 2.1 |
| Render, 200 tracks with sends and buses (184.5 s; its compressors, EQs and reverbs are skipped by today's renderer) | 11.8 |
| `time_stretch` 0.8× / 1.25× | 0.92 / 1.00 |
| `time_stretch` 0.8× keeping formants | 1.01 |
| `pitch_shift` +3 semitones | 1.02 |
| `pitch_shift` −5 semitones keeping formants | 1.58 |

Read for sizing (**estimate**): a typical edit (a stretch, a shift or a render of a few tracks) costs about one CPU second per minute of audio, so one core serves roughly 60 audio-minutes of such work per minute. A big multitrack render is the expensive case, at about 0.06 s per track-minute. Concurrent renders do not speed each other up and memory grows linearly with them (the #960 report), so the server should queue renders per core rather than run them in parallel.

**Transcription and diarization per minute of audio (ADR 0013 §9 row 0).** Measured on 2026-12-21 in [ML run 50894303316](https://github.com/laadtushar/edytlab/actions/runs/50894303316) (branch `claude/project-thread-it71j1`, commit `4727548`), on GitHub's `ubuntu-22.04` hosted runner (4 vCPUs), release build, by `crates/tools/tests/transcribe_cost_probe.rs` and `diarize_cost_probe.rs`. Each runs the real tool once on its fixture to load the model, then on about five minutes of that fixture repeated, and reads resident memory from `/proc/self/status`. Times are wall clock with four threads available, not CPU time. Each cell gives that run, then a second run of the same commit's probes in [ML run 50908941727](https://github.com/laadtushar/edytlab/actions/runs/50908941727) (commit `5ff22ae`), on the same runner label later the same evening.

| Tool (model) | Audio | Seconds per minute of audio | Model load + first clip | Peak resident | Resident after |
|---|---|---:|---:|---:|---:|
| `transcribe` (whisper-base) | 306.9 s of `speech_words.wav` repeated | 1.74 / 3.67 | 0.85 / 1.88 s (7.3 s clip) | 816 / 819 MiB | 798 / 772 MiB |
| `diarize` (speaker-diarization, no speaker count) | 328.0 s of the AMI excerpt repeated | 4.99 / 13.37 | 2.82 / 7.54 s (40 s clip) | 386 / 363 MiB | 347 / 324 MiB |

The same probes on the four-core cloud container this was written from gave 3.89 and 8.56 s per minute and peaks within 3 % (823 and 398 MiB), between the two runner runs. **Memory repeats within 6 %; speed does not**: the same runner label gave times 2.1 and 2.7 times apart, so hosted runners differ from run to run, and a sizing figure should take the slower run. Read for sizing (**estimate**): stems cost about 36 s per audio-minute on that runner label (ADR 0013 §6), so transcription is about 10 to 20 times and diarization about 3 to 7 times cheaper, and the memory each keeps (the loaded model stays for the process) is under 1 GB.

**An idle workspace (ADR 0013 §1, §9 row 0).** Measured by `crates/app-core/tests/idle_workspace_probe.rs` in [ML run 50908941727](https://github.com/laadtushar/edytlab/actions/runs/50908941727) (commit `5ff22ae`), on the same `ubuntu-22.04` runner label, release build. An idle workspace is `Workspace::new()` (its dispatcher with every built-in tool), a new project open, and an agent built for the active provider with a placeholder key; nothing is sent.

| Process resident memory | MiB |
|---|---:|
| Before any workspace | 5.0 |
| After the first (includes one-time statics) | 13.2 (+8.2) |
| After 20 more | 25.8 |
| Each further idle workspace | **0.63** |

The four-core cloud container gave 0.62 MiB per further workspace with 20 and with 100 more (100 more reached 73.6 MiB). Read for sizing (**estimate**): idle workspaces do not limit `max_workspaces_per_process`; a thousand would be under 1 GB. The limit is what a busy one holds: a render (171 MiB for the 200-track approximation), a loaded speech model (about 800 MiB, once per process) or a stem run (about 3 GB). A project with long audio, a long conversation or MCP servers holds more than this and is not measured here.

**`cargo check --target wasm32-unknown-unknown`.**

| Crate | Builds unchanged | What blocks it |
|---|---|---|
| `audio-dsp` | Yes | — |
| `audio-time` | Yes | — |
| `audio-decoder` | No | A compile-time assertion that `panic = "unwind"`, because the Opus decoder runs inside `catch_unwind` (#908). `wasm32-unknown-unknown` builds with `panic = "abort"`. |
| `session` | No | `uuid` needs a randomness source on `wasm32` (its `js` feature). `live::identify` and its `Pin` type exist only for Unix and Windows. |
| `audio-engine`, `audio-analysis` | No | The two blockers above, through their dependencies. |
| `tools` | No | `ml-pipeline` loads ONNX Runtime with `libloading` (`ort`'s `load-dynamic`), which has no `wasm32` target, and has the same `catch_unwind` assertion. |

With `uuid`'s `js` feature, a stub `identify` for other targets and the assertion bypassed (a throwaway experiment, not committed), `audio-decoder`, `session`, `audio-engine` and `audio-analysis` all pass `cargo check`. That covers symphonia, hound, the Opus decoder, `flac-codec`, `rusty_mp3`, `rusty-opus`, `rubato` and `realfft`. The M4A/AAC path has no decoder there, because it uses the operating system's (`os_aac`); a browser would need WebCodecs for it.

What this settles for B against C:

- **The render path can plausibly reach the browser** (option C's preview). The cost is the three blockers: a randomness source, a folder identity for a non-Unix, non-Windows target (or that code kept out of a browser build), and a panic story for the Opus decoder. The last is the real one: either build with `panic = "unwind"` (nightly `-Zbuild-std` or WebAssembly exception handling), or contain a decoder panic another way.
- **ML cannot go to the browser as it is.** `ort` with `load-dynamic` does not build for `wasm32`; ML in a browser would mean `onnxruntime-web` and a second inference path. ML stays on the server under A and C.
- **Not yet known:** whether these crates link and run in a browser, and whether their output matches native bit for bit ([§9](#9-unverified)). `cargo check` does not link.

**1. Core extraction (desktop only).**
- Move command families into the core crate one at a time behind shims. Make progress and cancel per workspace ([§4(b)](#4-recommended-architecture-a-then-c)).
- *Exit:* all CLAUDE.md acceptance gates green, no behaviour change, `cargo tree` for the core crate shows no `tauri`, and the text-scanning tests ([§4(a)](#4-recommended-architecture-a-then-c)) still guard what they guarded.

**2. Frontend `Transport`.**
- Introduce the interface and the Tauri implementation, then move the eight direct imports behind it.
- *Done:* `lib/transport/` holds the interface, `tauri.ts` and `http.ts` (ADR 0013 §2's wire, chosen at build time by `VITE_EDYTLAB_TRANSPORT=http`; ADR 0013 §9 row 6); `src/__tests__/transportImports.test.ts` is the guard for both. The server `http.ts` talks to is `crates/web-server` (`edytlab-server`), built and in private test, not open to the public.
- *Exit:* no `@tauri-apps` import outside the Tauri transport module, enforced by a guard in the style of `lib/no-node-globals.ts`, with the vitest and e2e gates green.

**3. axum server (single tenant, dev only).**
- Designed in [ADR 0013](adr/0013-web-server.md) (Accepted, 2026-12-20): the routes are `POST /api/cmd/:name`, an SSE stream at `/api/events` and `/api/file`, not the `/rpc/:command` and `/events` of [§4(e)](#4-recommended-architecture-a-then-c), and the process model, `Host` trait, storage, security and PR order are there.
- `/rpc/:command`, the SSE stream and the file route over local disk, bound to localhost.
- *Exit:* a subset of the Playwright e2e suite runs against the real server instead of `mockIPC`.

**4. Tenancy, storage, auth and keys.**
- Per-user roots, object storage with a conditional write on `head`, the path resolver for commands and tools, a server `KeyStore` and an auth provider (Clerk, Auth.js or a Supabase JWT, per the issue).
- *Exit:* a test proves user A cannot read or write user B's files or events, and deletion works end to end, including the retention rules for backups.

**5. Unsafe capabilities.**
- Turn off MCP stdio, `install_plugin` and `batch_apply` over server folders on the web. Fix each provider's base URL by provider id. Allow remote MCP only, from an allow-list.
- Move recording to `getUserMedia` and an AudioWorklet, then upload.
- *Exit:* the [§7](#7-security-risks-of-hosting) rows for RCE, SSRF and path escape each have a test.

**6. Hosting and operations.**
- A long-lived container platform (Fly Machines, Railway, Render, ECS or Cloudflare Containers, per the issue), quotas, metering, observability and backups.
- *Exit:* a load test at the target concurrency, using the Phase 0 numbers.

### Load test results

Measured on 2026-12-25 against main `b4dd43d8` (unchanged in `crates/` up to `a890ee96`). The setup was the deploy kit run locally behind Caddy, the Supabase stand-in, and `--stand-in-model`. The scripts and how to rerun them are in [`scripts/load-test/`](../scripts/load-test/README.md) (#1197).

**These figures are for x86, not Arm.** The server container was held to `cpus: 2.0` and `mem_limit: 10g` to match the planned free server's 2 OCPU and the kit's limit. It ran on an Intel x86 cloud sandbox with cgroup v1. The free server is an Arm Ampere A1, so its render and import times will differ. **The Arm figures need the real server**: rerun these phases there once it exists.

Each person imported the same 4.8-minute, 9.3 MB mp3. Memory is the peak `docker stats` reading, which on cgroup v1 includes file cache, so it varies from run to run.

| Phase (20 people at once unless stated) | p50 | p95 | Peak memory | Result |
|---|---:|---:|---:|---|
| Sign in, make a project, upload and import | 5.1 s | 8.9 s | 0.3 GiB | 20/20 |
| Render one track | 2.0 s | 4.0 s | 0.7 GiB | 20/20 |
| Render eight tracks | 6.6 s | 12.2 s | 0.7 GiB | 20/20 |
| Render 32 tracks (three runs) | 25–27 s | 47–49 s | 0.8–2.0 GiB | 20/20 |
| Render 128 tracks (three runs) | 104–123 s | 186–218 s | 0.6–0.9 GiB | 20/20 |

What these show:

- **Memory is not the limit at 20 people.** The highest peak was 2.0 GiB of the 10 GiB limit, and the server's audio budget (4096 MiB) was never the refusal. CPU was the limit: it sat at the 2-core cap during every burst.
- **Renders queue rather than fail.** The process runs one render at a time (`tools::render::MAX_CONCURRENT_RENDERS` is 1), and `workspace_status` showed 19 of 20 waiting. So the last of 20 people waits for the 19 renders ahead of them. With 128-track projects that wait is over 3 minutes. Time in the queue is not charged to the daily render allowance, which counts render time.
- **Sign-ins share one address in this test.** The server allows 20 sign-ins a minute per address, so setup includes waits on 429. That is realistic for a shared network, and pessimistic otherwise.

**Moving people out and back in.** With all 20 places idle, five more people arrived. The five longest-idle workspaces were moved out, each person's event stream got `workspace://evicted`, and each one's next command reopened their project by itself (8/8 tracks back, through the `x-edytlab-project` header). Nobody was moved out while a request of theirs was running.

**What person 21 sees when the server is full.** With all 20 workspaces holding a render, person 21 can sign in, but every command answers `503 {"error":"the server is full; try again in a minute"}`, including `create_project` and `open_project`. None of the 20 is moved out. Once renders finish and places go idle, person 21's next try opens a project (200). The screenshots are on PR 1410. At the time, the start screen looked normal while the boot reads failed, and the message appeared only inside the New project dialog. Since #1408, the refusal carries `Retry-After: 60` and `"full": true`, and the page says the server is full above the app, with a Reload button.

**Found by this test, and since fixed:**

- #1407: an upload the server refused before reading its body (rate, disk mark, import time, no workspace) reached the browser as a blank 502 through Caddy. The server now answers at once and reads and drops the rest of the body, up to 64 MiB or 10 s (`files::REFUSED_LINGER`), so the answer gets through.
- #1408: the "server is full" 503 had no `Retry-After` and no page notice (above).
- #1409: every project open in the container logged a warning about the read-only lock folder. The server now keeps its locks under the data root, in `locks/`.

**Not measured:** Arm (above); stem separation, transcription and AI chat under load (each runs through its own queue and allowance); more than one upload per person; real Supabase.

**7. Compliance and launch.**
- The hosted privacy policy and terms, data processing agreements, region pinning and retention. The site separates desktop and hosted copy ([§6](#6-privacy-and-local-first)).

**8. Optional, option C.**
- A WASM preview in the browser, if Phase 0 shows it is feasible and latency needs it.
- GPU ML workers (Modal or RunPod serverless, per the issue) only after #385 (stem separation) lands; #383 and #384 are done. The issue records that Fly GPUs are deprecated (verify).

## 9. Unverified

- Whether the decoder, encoder and render crates link and run in a browser. They pass `cargo check` for `wasm32` after three changes ([phase 0 results](#phase-0-results)), which compiles but does not link.
- `onnxruntime-web` / WebGPU model sizes. `ort` as the app uses it (`load-dynamic`) does not build for `wasm32` ([phase 0 results](#phase-0-results)).
- Whether render output is bit-identical between native and WASM. The invariant in `crates/audio-engine/src/render.rs` is stated across Mac and Windows; whether `wasm32` math matches is untested.
- The cost of building a `ToolDispatcher` per workspace. Release-build DSP throughput on one Linux machine is in [phase 0 results](#phase-0-results); other instance types are not measured.
- Third-party storage, compute and GPU prices, and the issue's monthly ranges.
- Browser-direct LLM calls (CORS) for each provider, including Ollama.
- Safari eviction of OPFS.
- That tools report progress only from the thread that called them (needed for the scope approach in [§4(b)](#4-recommended-architecture-a-then-c)).
- Anything legal in [§6](#6-privacy-and-local-first).

## 10. Decisions needed from the owner

From the issue:

- [ ] Go or no-go, and which option (recommended: A, then C).
- [ ] Hosting provider and region.
- [ ] Key model: bring your own, managed, or both.
- [x] Pricing and billing. Decided 2026-12-23 by the owner: the hosted version is free, and its AI chat runs on the user's own key.

Raised by this evaluation:

- [ ] Whether a hosted mode may ship under the edytlab name, given the local-first positioning ([§6](#6-privacy-and-local-first)).
- [ ] Bring-your-own keys only at first, or managed keys from the start.
- [ ] Whether recording and MCP are needed in a first hosted version. Leaving them out removes most of [§7](#7-security-risks-of-hosting).
- [ ] Whether the browser-side LLM sub-option is worth its cost for the sake of Ollama and keeping keys off the server.

## 11. What this document does not do

- It adds no code, and changes no behaviour.
- It changes no privacy policy, README or site copy.
- It makes no claim about stem separation beyond what shipped: the tool and the Stem model row that downloads its model are in releases since v0.9.4 (#385). Transcription runs once the speech model is downloaded (#383, #384).
- It does not decide anything in [§10](#10-decisions-needed-from-the-owner).
