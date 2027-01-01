---
title: "System architecture"
description: "Workspace layout, the AI subsystem, tool dispatch, the session graph, the audio engine, IPC and the security model."
---

> **Audience:** Engineers contributing to the core, extending the tool surface, or adding LLM providers.
> For a product-level overview start with the [root README](https://github.com/laadtushar/edytlab#readme).

---

## Table of Contents

1. [High-Level Architecture](#1-high-level-architecture)
2. [Rust Workspace Layout](#2-rust-workspace-layout)
3. [Frontend (Tauri Shell)](#3-frontend-tauri-shell)
4. [AI Subsystem](#4-ai-subsystem)
5. [Tool Dispatch System](#5-tool-dispatch-system)
6. [Session Graph (DAG)](#6-session-graph-dag)
7. [Audio Engine](#7-audio-engine)
8. [ML Pipeline](#8-ml-pipeline)
9. [Memory and Skills](#9-memory-and-skills)
10. [Agent Profiles and MCP Servers](#10-agent-profiles-and-mcp-servers)
11. [IPC and Event System](#11-ipc-and-event-system)
12. [Security Model](#12-security-model)
13. [Data Flow: Single User Turn](#13-data-flow-single-user-turn)
14. [Extension Points](#14-extension-points)

---

## 1. High-Level Architecture

```
┌─────────────────────────────────────────────────────────────────────────────┐
│  PRESENTATION LAYER  (Tauri WebView — React 19 + Vite 7 + Tailwind 4)      │
│                                                                             │
│  ┌──────────────┐  ┌───────────────┐  ┌──────────────┐  ┌───────────────┐ │
│  │  Timeline    │  │  Chat Panel   │  │  GraphView   │  │   Settings    │ │
│  │  (WaveSurfer)│  │  (streaming)  │  │  (@xyflow)   │  │   (all CRUD)  │ │
│  └──────────────┘  └───────────────┘  └──────────────┘  └───────────────┘ │
└─────────────────────────────────┬───────────────────────────────────────────┘
                                  │  tauri::command (IPC) + Tauri events
┌─────────────────────────────────▼───────────────────────────────────────────┐
│  APPLICATION LAYER  (Rust)                                                  │
│                                                                             │
│  apps/desktop/src-tauri: commands/ (~110 commands)  ·  lib.rs (setup)       │
│  crates/app-core: state.rs (Workspace)  ·  events.rs  ·  project.rs  ·  …    │
└───────────┬──────────┬────────────────────┬──────────────┬──────────────────┘
            │          │                    │              │
     ┌──────▼──┐  ┌────▼────┐  ┌──────────▼───┐  ┌──────▼──────┐
     │  crates/│  │ crates/ │  │    crates/   │  │   crates/   │
     │  ai     │  │ tools   │  │    session   │  │   audio-*   │
     │  agent  │  │115 tools│  │    DAG store │  │   ml-*      │
     └──────┬──┘  └────┬────┘  └──────────┬───┘  └──────┬──────┘
            │          │                  │              │
     ┌──────▼──────────▼──────────────────▼──────────────▼──────┐
     │  SHARED STATE  (Arc<Mutex<_>> in Workspace)                │
     │  Store · Agent · Clipboard · PlanGate            │
     └───────────────────────────────────────────────────────────┘
                               │
     ┌─────────────────────────▼──────────────────────────┐
     │  EXTERNAL SERVICES (network only for LLM tokens)   │
     │  Anthropic · OpenRouter · OpenAI · Groq · Gemini   │
     │  Ollama — a local daemon by default, no key        │
     │  ChatGPT plan — browser sign-in, no key            │
     └────────────────────────────────────────────────────┘
```

### Design Invariants

| Invariant | Where Enforced |
|-----------|---------------|
| Desktop app: audio bytes never leave the machine | Engine runs 100% in-process; ONNX models are local |
| Desktop app: API keys never touch edytlab servers | Keys go directly to provider endpoints |
| Every edit is non-destructive | Session DAG — original files are read-only |
| All tool calls are deterministic | Tools mutate `SessionState` only, no side effects outside the store |
| Concurrent access is deadlock-free | Store lock dropped before a render takes its permit (ADR 0011) |

---

## 2. Rust Workspace Layout

```
edytlab/
├── Cargo.toml                    # Workspace root — resolver = "2", edition 2021
├── rust-toolchain.toml           # Pinned toolchain: 1.94 + rustfmt + clippy
├── apps/
│   ├── desktop/src-tauri/        # Tauri 2 shell
│   └── cli/                      # edytlab-cli: one headless agent turn (E2E tests, smoke runs)
└── crates/
    ├── ai/                       # LLM abstraction, agent loop, keychain
    ├── agent_profiles/           # Per-session model + tool-whitelist profiles
    ├── app-core/                 # Application state and the logic behind the commands, no Tauri (ADR 0012); the desktop re-exports it
    ├── audio-analysis/           # BPM, key, beat-grid, transient detection
    ├── audio-decoder/            # file decode: symphonia (WAV, MP3, FLAC, Ogg Vorbis, AIFF) plus a pure-Rust Opus codec, and ALAC in M4A, everywhere; M4A/AAC by the OS on macOS and Windows
    ├── audio-dsp/                # Sample-level DSP shared by tools and renderer (no deps)
    ├── audio-engine/             # DSP graph + offline render
    ├── audio-time/               # Pitch-shift / time-stretch primitives (Phase 2)
    ├── mcp/                      # MCP client: server lifecycle + JSON-RPC dispatch (edytlab as a client of others)
    ├── mcp-server/               # edytlab-mcp: the tools served over stdio MCP for one project (ADR 0010)
    ├── web-server/               # edytlab-server: app-core's command registry over HTTP for the hosted version (ADR 0013, in progress)
    ├── memory/                   # Global/project markdown memory fragments
    ├── ml-demucs/                # Stem separation: HT-Demucs v4 on ONNX Runtime, streamed (run by the `separate_stems` tool, #385; the model is downloaded from the Stem model row in Settings → Account)
    ├── ml-diarize/               # Speaker diarization via ONNX pyannote segmentation + WeSpeaker embeddings (run by the `diarize` tool, #831, on the speaker model the user downloads in Settings, #168)
    ├── ml-pipeline/              # Shared ONNX runtime gate, model downloader + the user-started speech-model download, and inference cache (the installers carry the runtime, #383)
    ├── ml-whisper/               # Transcription via ONNX Whisper-base (run by the `transcribe` tool on the model the user downloaded, #384)
    ├── recorder/                 # Microphone capture to WAV; recording-latency measurement; the punch-in's monitor and take (cpal)
    ├── session/                  # DAG data model, node store, fork/diff/compare
    ├── skills/                   # User skill library with trigger evaluation
    └── tools/                    # 115 deterministic audio-editing tools
```

### Dependency Graph (simplified)

```
apps/desktop/src-tauri
    ├── crates/app-core           (Workspace, open project, provider settings, ChatGPT session, ...; no Tauri)
    ├── crates/ai
    │   ├── crates/session
    │   └── crates/tools
    │       ├── crates/audio-engine
    │       │   └── crates/audio-decoder
    │       ├── crates/ml-demucs
    │       │   └── crates/ml-pipeline
    │       ├── crates/ml-diarize     (the `diarize` tool, #831; the desktop reaches it only through tools)
    │       │   └── crates/ml-pipeline
    │       └── crates/ml-whisper
    │           └── crates/ml-pipeline    (the ONNX Runtime gate only; it builds its own `ort` session)
    ├── crates/recorder           (cpal input; one output for the latency sweeps)
    ├── crates/memory
    ├── crates/skills
    ├── crates/agent_profiles
    └── crates/mcp

crates/mcp-server             (the `edytlab-mcp` binary; not a dependency of the desktop)
    ├── crates/tools
    ├── crates/session
    ├── crates/skills
    └── crates/audio-engine

crates/web-server             (the `edytlab-server` binary; not a dependency of the desktop, ADR 0013)
    ├── crates/app-core
    ├── crates/ai               (without the OS keychain)
    ├── crates/audio-decoder
    ├── crates/audio-engine
    ├── crates/ml-pipeline
    ├── crates/session
    └── crates/tools
```

**Key principle:** `session` and `audio-engine` have no dependency on `ai` — the AI layer is a consumer, not a foundation.

---

## 3. Frontend (Tauri Shell)

### Technology Stack

| Layer | Technology |
|-------|-----------|
| Runtime | Tauri 2 (Rust + WRY WebView) |
| UI framework | React 19 with concurrent features |
| Build tool | Vite 7 |
| Styling | Tailwind CSS 4 |
| Waveform | WaveSurfer.js 7 |
| Graph view | @xyflow/react 13 |
| Animations | CSS transitions on shared tokens (no animation library — see [motion-audit.md](./motion-audit.md)) |

### Component Tree

```
App.tsx
├── AppHeader
│   ├── Logo + project path
│   ├── PlaybackControls (transport)
│   └── SettingsGear → Settings modal
├── MainContent (split pane)
│   ├── LeftPane (one view at a time — `LeftView` in src/lib/views.ts)
│   │   ├── Timeline (wavesurfer, tracks, markers, playhead)
│   │   │   ├── Ruler (a click opens the label lane's name box)
│   │   │   ├── MarkerLayer
│   │   │   └── LabelLane (below the tracks, passed in as `belowLanes`)
│   │   ├── TranscriptPane
│   │   └── GraphView (xyflow DAG visualization)
│   └── RightPane
│       └── Chat
│           ├── MessageBubble[]
│           │   └── ToolBadge[]
│           ├── ThinkingIndicator
│           ├── EmptyState (no audio loaded)
│           └── ChatInput + CapabilitiesMenu
├── ABCompareBar (when compareMode active; lists what each side's render leaves out)
├── ShortcutsOverlay (? key)
├── ErrorBanner (API key / render errors)
└── RenderWarningsNotice (stored effects a render leaves out: an ErrorBanner in its warning tone)
```

The tree is conceptual: `PlaybackControls`, `MainContent`, `LeftPane`/`RightPane` and `ChatInput` are regions of `App.tsx`, `AppHeader.tsx` and `Chat.tsx`, not components of their own.

### State Management

All session state lives in Rust (`Workspace`). The frontend is intentionally thin — it:
1. Sends commands via `tauri-bridge.ts`
2. Receives Tauri events (`agent://text-delta`, `agent://tool-call`, `agent://node-created`, `agent://done`, …)
3. Derives local UI state from the command responses

Local React state: `head`, `audioPath`, `rendering`, `leftView`, `compareMode`, `markers`, `showShortcuts`, `selection`. The session's reads (tracks, history graph, labels, transcript, render warnings) are TanStack Query queries under `['session', …]`, with a query client per mounted `App` (`lib/sessionReads.ts`). Everything that changes the session goes through `useSession`'s `edit` (a command that returns a head) and `move` (undo, redo, Set as head, Accept B, opening a project, Save As, a punch-in's reconcile): mutations in one `'session'` scope, so they run one at a time in the order made, each taking its command, the head it returns and the reads it changes from `lib/sessionCommands.ts`, which only `useSession` imports. A turn cancels the reads it can change before it runs and asks for them again when it settles; the lanes draw the session's track list with the user's held controls over it (the `variables` of the pending mutations, `lib/heldControls.ts`). This is [ADR 0001](./adr/0001-session-state-in-the-window.md), built through Stage 4. Most local state is not persisted; where you were — head, zoom, selection and playhead — is saved to `<project>/.audiograph/view.json`, and the zoom, selection and playhead are restored on open (`src/lib/viewState.ts`, `crates/app-core/src/project.rs`). The saved head is not: it can lag the store's `HEAD`, and obeying it would move `HEAD` back on disk, so opening a project (and launching) keeps the head the store reports (#507).

### Tauri Bridge (`src/lib/tauri-bridge.ts`)

Type-safe wrapper over the frontend's `Transport` (`src/lib/transport`, #1101), whose Tauri implementation (`transport/tauri.ts`) is the only module that imports `@tauri-apps/*` (`__tests__/transportImports.test.ts`); the hosted version's browser build supplies another, `transport/http.ts` (ADR 0013). Every command and event has a TypeScript signature that mirrors the Rust return type. See [API Reference](./api-reference.md) for the full catalogue.

```typescript
// All commands return Promise<T> and throw on Rust Err(_)
await bridge.saveProviderSettings({ provider: "anthropic", key: "sk-ant-..." });
const head = await bridge.getSessionHead();

// Events use unlisten pattern
const unlisten = await bridge.onTextDelta((chunk) => {
  appendToMessage(chunk);
});
// later:
unlisten();
```

### WaveSurfer Quirks

- `wsRef.current.zoom()` throws `"No audio loaded"` until `duration > 0`. Always guard:
  ```typescript
  if (!wsRef.current || duration === 0) return;
  ```
- `onWheel` JSX prop is passive in Chromium/Tauri. Use `addEventListener("wheel", handler, { passive: false })` via `useEffect` for Ctrl+scroll zoom.
- Multiple `window.addEventListener("keydown")` handlers do **not** stop each other via `e.stopPropagation()`. Guard with a state flag instead.

---

## 4. AI Subsystem

### Core Types

```rust
// crates/ai/src/lib.rs

pub struct LlmConfig {
    pub provider: Arc<dyn LlmProvider>,
    pub credential: Credential, // an API key from the keychain, or the signed-in ChatGPT session (`Credential::ChatGpt`)
    pub model: String,
    pub base_url_override: Option<String>,
    pub effort: Option<Effort>, // reasoning effort; read via effective_effort()
}

pub enum AgentEvent {
    TextDelta(String),
    ToolCallStart { name: String, id: String },
    ToolCallEnd   { id: String, ok: bool, view: Option<ToolView> },  // view: a result's chart/player, or the setup card of a failed `transcribe`, `diarize` or `separate_stems`
    ToolCallNotRun { id: String },   // announced, never dispatched: not a failure
    NodeCreated(NodeId),
    Done,
    Plan { steps: Vec<serde_json::Value> },
    PlanRejected,
    PlanUnavailable { reason: String, first_edit_held: bool },
}

pub struct Agent {
    cfg:          LlmConfig,
    http:         reqwest::Client,
    dispatcher:   Arc<Mutex<ToolDispatcher>>,
    store:        Arc<Mutex<Store>>,
    clipboard:    Arc<Mutex<Option<tools::Clipboard>>>,
    conversation: Vec<Message>,
    plan_gate:    PlanGate,
    plan_first:   bool,
    memory:       Option<Arc<MemoryStore>>,
    skills:       Option<Arc<Mutex<SkillLibrary>>>,
    profile_body: Option<String>,
    tool_whitelist: Option<Vec<String>>,
}
```

### Agent Turn Lifecycle

```
User text
    │
    ▼
┌───────────────────────────────────┐
│  Build system prompt              │
│  · Base instructions              │
│  · Memory fragments (global +     │
│    project, if any)               │
│  · Matching skill bodies          │
│  · Active profile body            │
└─────────────┬─────────────────────┘
              │
    ┌─────────▼─────────┐
    │  POST to provider  │◄─── WireCodec::serialize_request()
    │  endpoint (SSE)    │     WireCodec::parse_stream_chunk()
    └─────────┬──────────┘
              │  stream chunks
    ┌─────────▼──────────────────────┐
    │  Tool call loop (max 20/turn)  │
    │  1. Collect tool_use blocks    │
    │  2. Dispatch to ToolDispatcher │
    │  3. Append tool_result         │
    │  4. Re-request if more calls   │
    └─────────┬──────────────────────┘
              │
    ┌─────────▼──────────────────────┐
    │  Emit AgentEvents via Tauri    │
    │  (text deltas + tool events)   │
    └────────────────────────────────┘
```

### Tool budget

A turn may make at most `MAX_TOOL_CALLS_PER_TURN` (20) tool calls, counted over
every step of the turn. It is protection against a model that never stops
calling tools, not an error condition: one sensible mastering pass is 7 to 10
calls. The budget is stated to the model in its system prompt (one line, built
from the constant, appended to the mode's base prompt), so it can plan within it.

When a step's calls would go past the budget, the loop does not run that step.
Each of its `tool_use` blocks is answered with an `is_error` `tool_result` saying
it was not run because the budget was reached (and `ToolCallNotRun` is
emitted for each, so no badge is left "running" and none reads as a failure). It then makes **one last
request with tools off** (`tool_choice: none`; the tool definitions stay in the
request because the history holds tool calls, which Anthropic rejects without
them) so the model says what was done and what is left. That text streams as
normal and the turn ends with `Done`, not an error. Edits already made stay as
ordinary undoable nodes. If the last request itself fails, the turn ends with that
request's error.

The check comes before the Plan first gate below, so a step that cannot run is
never shown for approval.

### A refused step

When a streamed response ends with `stop_reason: "refusal"` (the provider's safety classifiers stopped the model, often with no content), the loop does not treat it as an ordinary reply (#1102). It runs none of the step's calls (each announced call gets `ToolCallNotRun`, and no `tool_use` is left in the history), shows the notice "The model declined to continue with this request, so it stopped here." (with a line that what already ran can be undone when earlier steps made edits) as a text delta that is not stored in the history, withdraws the user's message when nothing answered it so the next message is not joined onto the refused one, and ends the turn with `Done`.

### Plan first

With **Plan first** on, no edit runs without approval. The approval is a
`Plan` event, answered by `approve_plan` / `reject_plan`, and which one is shown
depends on whether the model wrote a plan:

| Situation | What happens |
|-----------|--------------|
| The model writes a plan | The plan card is shown; the turn waits. Approving lets every edit run, as before. |
| No plan, with Plan first on (the model did not write one, or planning failed in any way) | `PlanUnavailable { first_edit_held: true }`, then the turn goes on. The first model step with a call that would change the session is **held before any of it dispatches**, and its concrete tool calls are shown on the same card. Approve: that step runs and the rest of the turn is ungated. Decline: nothing runs, each held call reads "not run" (`ToolCallNotRun`), the model is told the user declined, and the turn ends with `PlanRejected`. Edit the descriptions: nothing runs, each held call reads "not run", and the model is given the revision (each step as `tool — description`) and proposes again, which is held in turn. |
| No plan, mashup request, Plan first off | `PlanUnavailable { first_edit_held: false }` and the turn proceeds with no gate. |
| A turn whose calls only read the session, or only fill the app's caches (`audition_effect`, `render_preview`) | Never held. |

With no answer within five minutes nothing runs, each held call is answered "not
run" (`ToolCallNotRun`), and the turn ends with `PlanTimeout`.

The toggle survives a restart (#569). `set_plan_first` applies the choice and
writes it to `~/.edytlab/settings.json` (`crates/app-core/src/settings.rs`, beside
`recents.json` and `mcp.json`), replacing the file atomically and keeping any
field it does not know; setup reads it before the window can ask for anything,
and `get_plan_first` tells the chat box what is in force. A missing, unreadable
or corrupt file means off and never blocks launch. A write that fails still
applies the choice until the app quits, and `set_plan_first` reports it. It is
not in the keychain, because the keychain may be waiting on an unlock prompt
when the agent is built (#497).

"Would change the session" is `Tool::mutates()`, which defaults to `true`: a new
tool, and every MCP tool, is held unless it is deliberately marked read-only.
A tool that writes only the app's own caches is not a mutation, where a cache is
content-addressed, bounded and rebuildable: `.audiograph/previews/` and
`.audiograph/auditions/` (both `PreviewCache`, size-capped, evicting their least
recently used entries) and `derived/track-<hash>.wav` (no size cap; at most one
per clip list a node holds, and the reclaim sweep removes the ones only history
holds). That is why `audition_effect` and `render_preview` run without a card. A
tool that leaves any other file, such as a temp file that outlives the call, is on
the other side of the line, so `render_preview` stores even a ranged render in the
cache (under a key that names the range) and fails rather than write elsewhere
(#535). One more thing a read-only tool may write is audio put back:
`render_preview` of a node whose audio a history sweep removed first rebuilds it
(`rederive::materialize`), which writes `derived/<hash>.wav` files for that node
and the history it is rebuilt from. Each is byte-identical to the file that was
there, under the name the node already references, so the project holds nothing it
did not already name; the reclaim sweep bounds them, not a cap.
`crates/tools/tests/read_only_tools.rs` pins the read-only list by name, so
widening it is a reviewed change, and checks that each tool on it leaves nothing
in the project but cache entries and audio put back (exactly the files a swept
node names), and names only cache entries in its result.
`ToolDispatcher::would_mutate` answers for a specific call and shares its
pre-dispatch checks with `invoke`, so a call that would be refused (turned off,
unknown, invalid arguments) is not held.

The shared approval path (opening the gate, the five-minute timeout, the card's
steps, the bookkeeping for a step that does not run) is
`crates/ai/src/approval.rs`. The wait itself is the plan gate,
`crates/ai/src/plan_gate.rs` (ADR 0002): one `PlanGate` handle, held by the
`Agent` and by `Workspace`, with a `tokio::sync::oneshot` per card. `approval::ask`
opens the question before it emits the card and awaits it; the `approve_plan` and
`reject_plan` commands answer it without touching the agent's lock. An answer
takes the sender out of the slot, so a second click, a click with no card open
and a click after the timeout do nothing, and a turn that times out or is
dropped closes the question itself.

### Request size and small-context models

A request is the system prompt, the tool schemas and the conversation. For a
one-line message the tool schemas are nearly all of it, which a local model
with a small context cannot take: the native end-to-end run sent "Make track 0
louder by 6 dB." and a local server with an 8,192-token context refused it
(#395). `crates/ai/tests/request_size.rs` drives the real `Agent` against a mock
server, takes the first streaming request, and prints its parts. Read them with

```
cargo test -p ai --test request_size -- --nocapture
```

On v0.7.0 (`0bc50ce`, 2026-10-22), with ninety-four tools in the registry (the registry at that commit; this table is a dated measurement, not the current size). The full list has grown with the tools since the slim set landed (#479), when it was 54 KB for Anthropic and 57 KB as chat-completions JSON; the slim request has not:

| Request | System prompt | Tool schemas | Total |
|---------|---------------|--------------|-------|
| Anthropic (every tool) | 1.2 KB | 63.1 KB | 64.5 KB |
| A chat-completions provider sent every tool | 1.2 KB | 65.8 KB | 67.1 KB |
| Ollama (slim set, with the names line) | 2.3 KB | 6.3 KB | 8.7 KB |

The system prompt is a kilobyte, so the fix is fewer and terser tools, and only
for the provider that needs it. `LlmProvider::tool_set()` says which:

- **`ToolSet::Full`** (the default, and every hosted provider): every tool the
  turn permits, as the dispatcher lists them. **Anthropic must stay `Full`.**
  Its prompt cache keys on the whole tools-plus-system prefix, so a tool list
  that varied with the message would make every message a cache miss. That path
  is not touched. `request_size.rs` pins that Anthropic is sent every registered
  tool with the `cache_control` breakpoints, and ratchets the system prompt and
  the tool schemas separately, so growth shows up as a failing test whose
  message says to raise the constant deliberately.
- **`ToolSet::Slim`** (Ollama): `crates/ai/src/tool_selection.rs` builds the
  list once per turn from the tools the turn permits (so a disabled tool is
  never brought back), in this order of priority:
  0. `PINNED_WHEN_BLOCK_CUT` (`list_session`), only when the session block had
     to cut a list (see "The session block has a budget" below). It is sent
     outside the budget, so it takes nothing from the rest, and nothing is
     pinned for a session that fits;
  1. tools the user's message names, by name, by a distinctive word of it
     ("reverb", "pitch it up", "reversed") or by what people say instead
     ("remove the reverb" for `remove_effect`, "less harsh" for `de_esser`,
     "export each track separately" for `export_multiple`), the first
     mentioned first. Words that appear in many tool names, such as `track` or
     `region`, name none. The tools an approved plan names count here too, and
     a plan step's name is split at underscores, so `add_reverb` brings in
     `reverb`;
  2. the core list `SLIM_CORE_TOOLS` (the edits a message does not name: cut,
     pan, undo, export, gain);
  3. tools the assistant's latest message names, so "yes, do it" after "I could
     add a limiter or a de-esser" is shown those two;
  4. tools the system prompt points at in backticks (a profile or a matched
     skill);
  5. tools the model has already called in the conversation;
  6. tools the user named in earlier messages, the latest message first.

  They are added while the compacted descriptors stay within
  `SLIM_TOOLS_BUDGET_BYTES`, less what the session block takes past its
  allowance (see "The session block has a budget" below), then sorted by name. If everything permitted
  already fits (a small agent profile), all of it is sent. Each description is
  cut to its first sentence and the keywords the model can do without
  (`default`, `examples`, `title`, `additionalProperties: false`) are dropped;
  names, types, enums, bounds and `required` are kept. A tool whose
  description says it is not implemented in this build (none does now;
  `separate_stems` did until #385) is
  never selected and never listed: a small model that is offered one calls it,
  and it can only fail. `transcribe` was one, and `cut_words` and
  `remove_fillers`, which work on its transcript, were left out with it; it
  runs now (#384), so they are offered like any other tool.

  **The names line.** A model that is not shown a tool does not know it
  exists, so the permitted tools that were not sent are named, names only, in
  one line at the end of the system prompt ("More tools you can call by exact
  name…"). It comes from the same whitelist-filtered list as the selection, so
  a tool the profile or the Capabilities menu took away is in neither. The
  built-in tools come first and are always all listed (they come to about
  1 KB). The MCP tools follow, in name order, while the names stay within
  `SLIM_NAMES_BUDGET_BYTES` (1,718 B), and the line then ends "and N more",
  which counts MCP tools only. The order matters: an MCP wire name is
  `<server>__<tool>` and can sort ahead of every built-in name, so a cap that
  walked the names alphabetically would cut built-in tools that sort late to
  make room for MCP tools the user may never use (with sixty MCP tools that
  left 35 built-ins neither sent nor named). The line tells the two apart by
  the `__`, and a test fails if a built-in name ever has one. The budget is
  tight on purpose: the request that names a dozen tools sends the most
  schemas, and `request_size.rs` holds it 500 B under the bound with MCP
  tools registered. When everything was sent there is no line. A call to a
  listed tool by name works: the dispatcher validates it against the tool's
  full schema and the error says what is missing.

  **The set can change between turns.** It is chosen from the conversation
  so far, so a message that names a tool the earlier ones did not changes it,
  and a local server then has to process the prompt again from the tools on.
  What the user named is sticky (item 6) and so is what the model called
  (item 5): such a tool stays in the set until the budget needs the room for
  something newer, so a message that names nothing new keeps what the earlier
  ones named, and a tool does not drop out at the next message that does not
  repeat its name and come back at the next that does. What the assistant
  named is not: item 3 reads only its latest message, so a proposal is kept
  for the next message and is gone once a later reply does not repeat it. If
  it proposes a limiter and a de-esser, the user asks "what's a de-esser?"
  and the answer is about that alone, then "ok do both" is no longer shown the
  limiter (the de-esser stays, because the user named it). Making every
  assistant mention sticky would let a reply that lists what the model can do
  take the budget for the rest of the conversation. The names line follows the
  set, so it changes with it and only then.

  MCP tools are part of the registry, so the selection applies to them on
  Ollama like any other tool: one is sent in full when a message names it
  (their names are matched by the same rules), and otherwise it is listed by
  name.

**The session block has a budget (#573).** The system prompt carries a block
that lists the session (`crates/ai/src/session_context.rs`): the head node, its
length, every track with its clips, gain, pan and chain, every bus with its id,
its sends and its chain, the master chain, the selection and the markers. It
grows with the session, and nothing used to cap it: a six-track mix with three
buses left Ollama's first request 82 B under the bound, and thirty tracks went
past it. `render_block_within` now writes it within a byte budget that depends
on the tool set (`block_budget`):

- `SESSION_BLOCK_MAX_BYTES`, 8,000 B, for a provider sent every tool. It has
  the room, but pays for the block on every turn, uncached, since the block
  changes with every edit. A thirty-track mix with eight buses and forty
  markers (about 5.5 KB) is listed in full.
- `SLIM_SESSION_BLOCK_MAX_BYTES`, 2,300 B, for Ollama. The block also shares the
  request with the slim tools: what it takes past `SLIM_SESSION_ALLOWANCE_BYTES`
  (300 B, about a one-track session's block, which is what
  `SLIM_TOOLS_BUDGET_BYTES` was set against) comes off the tool budget
  (`slim_tools_budget`). So a session of any size makes about the request a
  one-track one does, and what a big session costs instead is the tools at the
  end of the order of priority above, which stay in the names line. At the cap
  the budget still holds the whole core, so a message that names nothing loses
  nothing.

A session that fits is written exactly as before. One that does not keeps the
fixed parts (head, length, master chain, selection, headers; a chain lists at
most 16 effects and a bus at most 8 sends) and cuts the three lists. Each gets
a share of what is left, tracks twice what buses and markers get, and a list
that needs less passes the rest on. Within a list the items the user's message
names come first (a track by its name or as "track 3", a bus or a marker by its
name), then for buses the ones a listed track sends to, then the rest in order;
what is shown keeps the list's own order. A cut list ends with a line that says
how many it left out of how many and how to reach them, such as
``…and 192 more tracks (200 in all), not listed here. `list_session` with what "tracks" pages through them; a tool's `track` takes any index up to 199.``
(#618). `list_session` (`crates/tools/src/tool/list_session.rs`) is a read-only
tool, so Plan first never holds it. It takes `what` (`tracks`, `buses` or
`markers`), `offset` and `limit`, and returns one page in the block's own lines
(they are written once, in `crates/tools/src/session_lines.rs`, and `ai` calls
that), a summary that says what range it showed of how many, and `next_offset`
while there is more. A page ends at 100 items or `PAGE_MAX_BYTES` (4,096 B of
the result as the model receives it), whichever comes first, so a
two-hundred-track page and a thousand-marker page each fit an 8,192-token
context (`ollama_a_page_of_a_huge_session_fits_an_8k_context`). On Ollama the
two-hundred-track session lists seven tracks, two buses and nineteen markers,
and the tool, pinned (item 0 above), lists the rest. The block is rendered once per turn with the rest
of `system`, so the thinking-block rule below is unaffected. `request_size.rs`
runs a thirty-track session and a two-hundred-track one with fifty buses and a
thousand markers, and holds every session's first request
`SESSION_HEADROOM_BYTES` (500 B) under the bound; the six-track mix with the
message that sends the most tools now leaves 1,080 B, and the two-hundred-track
session with sixty MCP tools registered still fits, 130 B under (it was 536 B
before the pinned `list_session` added its 393 B of schema to a cut session).

Three things stay as they were. The set and the names line are worked out once
per turn, so every round trip sends the same tools in the same order and
llama.cpp can keep the prompt it has already processed. The dispatcher still
validates a call against the tool's full schema, so shortening what the model
reads loosens nothing. And permission is the whitelist, not the slim set: a
permitted tool the model calls without having been shown it still runs.

When the context is still too small (a long conversation, or a large profile),
a 400 or 413 whose body says so becomes `Error::ContextTooSmall`
(`crates/ai/src/context_window.rs`) instead of "the model provider returned an
error". It recognises llama.cpp's `exceed_context_size_error`, the
`context_length_exceeded` code, and the wording of OpenAI, Anthropic and Gemini,
and carries the token counts when the server gave them. Its text names no
hosted provider and says what to change, using only what the app can do today:
reopen the project (the agent build in `agent_settings`, which opening a project and changing the
model both run, builds the agent afresh with an empty conversation; there is no
new-chat or clear-conversation control), choose a model with a larger context,
and for a local server raise its context (for Ollama its context length, for
llama.cpp `--ctx-size`). The server's own body is logged at `warn`, with the
status, where the error is produced. Ollama's own server typically
truncates an over-long prompt to its context length instead of refusing it, so
for Ollama the bound on the first request is what protects the model; the error
covers servers that do refuse.

### LlmProvider Trait

The single extension point for new LLM providers. Located at `crates/ai/src/provider.rs`.

```rust
pub trait LlmProvider: Send + Sync + Debug {
    fn id(&self) -> &'static str;
    fn base_url(&self) -> &str;
    fn default_model(&self) -> &str;
    fn classifier_model(&self) -> &str;
    fn translate_model(&self, model: &str) -> String;
    fn apply_auth(&self, req: RequestBuilder, api_key: &str) -> RequestBuilder;
    fn endpoint_path(&self) -> &str { "/v1/messages" }
    fn wire_format(&self) -> WireFormat { WireFormat::AnthropicMessages }
    fn requires_api_key(&self) -> bool { true }
    fn tool_set(&self) -> ToolSet { ToolSet::Full } // Slim for Ollama only
    fn supports_effort(&self) -> bool { false } // true for Anthropic and the ChatGPT plan
    fn list_models_path(&self) -> &str { "/v1/models" }
    fn responses_options(&self, req: &MessagesRequest) -> RequestOptions; // Responses only: the ChatGPT plan's tool layout
    fn label(&self) -> &str { self.id() }
}
```

### Supported Providers

| ID | Base URL | Auth | Default Model | Notes |
|----|----------|------|---------------|-------|
| `anthropic` | `https://api.anthropic.com` | `x-api-key` header | `claude-sonnet-5-6` | Native Anthropic format. The classifier is `claude-haiku-5-5` |
| `openrouter` | `https://openrouter.ai/api` | `Authorization: Bearer` | `anthropic/claude-sonnet-5.6` | Anthropic-compatible API. Its ids are its own and dotted (`anthropic/claude-haiku-5.5` is the classifier), so the defaults are consts of their own; an unqualified id is still prefixed with `"anthropic/"`, which is not guaranteed to resolve there |
| `openai` | `https://api.openai.com` | `Authorization: Bearer` | `gpt-6-luna` | Full translation: Anthropic shape → chat-completions → back. `gpt-6-luna` takes tools on Chat Completions only with `reasoning_effort: "none"`, which is sent for it (`openai_reasoning_effort`) |
| `groq` | `https://api.groq.com/openai` | `Authorization: Bearer` | `llama-3.3-70b-versatile` | Chat-completions; the same codec as OpenAI |
| `gemini` | `https://generativelanguage.googleapis.com/v1beta/openai` | `Authorization: Bearer` | `gemini-3.8-flash` | Gemini's OpenAI-compatible endpoint; reuses the same translation. The classifier is `gemini-3.5-flash-lite` |
| `ollama` | `http://localhost:11434/v1` | none (`requires_api_key() == false`) | `llama3.2` | Local daemon, OpenAI-compatible; reuses the same translation. The only provider sent the slim tool set by default (see [Request size](#request-size-and-small-context-models)) |
| `chatgpt` | `https://api.openai.com` (fixed) | `Authorization: Bearer` from the ChatGPT session, not a key (`credential_kind() == ChatGptOAuth`) | `gpt-6.1-sol`, a fallback: the account's own list is `GET /v1/models` | Sign in with ChatGPT, ChatGPT plan usage (preview, Plus and Pro). Responses API, `POST /v1/responses`. The desktop has its commands (#474 PR 5, see "ChatGPT in the desktop" below); Settings offers it as the **ChatGPT plan** card (PR 6), and the site and privacy page describe it (PR 7, with the v0.9.0 release) |

Every provider's base URL can be overridden per provider from Settings (`<provider>_base_url` in `provider-settings.json`), except `chatgpt`, which ignores it so its bearer token goes to one host.

`wire_format()` names the shape of a provider's requests and replies. `AnthropicMessages` is the default, `ChatCompletions` is what OpenAI, Groq, Gemini and Ollama speak, and `Responses` (`crates/ai/src/responses.rs`, #474) is OpenAI's Responses API, the only route Sign in with ChatGPT's plan tokens are accepted on. The Responses format differs throughout: the system prompt is `instructions`, the conversation is `input` items (`function_call` and `function_call_output` joined by `call_id`), function tools sit in one `namespace` tool, `store` is `false` and `stream` is `true` always, and the fields the preview refuses (`UNSUPPORTED_FIELDS`) are never sent. A turn succeeds only at `response.completed`; `response.failed`, `response.incomplete`, `error` and a stream that ends first are errors. Its one-shot calls (the classifier, the plan) are streamed too. The `chatgpt` provider (`crates/ai/src/chatgpt/provider.rs`, #474) is the one provider that speaks it: it answers `responses_options` with where its tool-layout ladder stands, and `ResponsesWire` (`wire.rs`) builds the body and reads the stream.

The `chatgpt` provider differs from the others in what it authenticates with and in what it does about it. It has no key: `credential_kind()` is `ChatGptOAuth`, and `LlmConfig.credential` is a `Credential::ChatGpt(session)` whose bearer is fetched, and renewed when it is about to expire, for every request (`LlmConfig::send_with` in `credential.rs`), with one renewal and resend on a `401`. The bearer goes to `https://api.openai.com` only: the provider ignores a base-URL override (`honours_base_url_override()` is `false`), and a session is refused by any other provider's config. The agent's tools go down a ladder driven by the `param` of a 400 (`ToolRung`, `LlmProvider::adapt_after_refusal`): the whole list in one `edytlab` namespace, then `ToolSet::Slim` in the namespace, then an `additional_tools` input item (its shape is a guess: the docs name it and show none), then plain top-level functions. A step never sends the same body twice, the loop picks the tools again and drops the thinking so far, and the rung that worked stays on the provider (`tool_rung()`, `with_tool_rung()`); only a real account can say where it stops. `include: ["reasoning.encrypted_content"]` is sent, and the response's `reasoning` items are kept as `redacted_thinking` blocks and echoed back within the turn, then dropped by `Conversation::invalidate_thinking` at the start of the next and when the tool layout changes (`ReasoningReplay` switches it off, and a 400 about `include` does so by itself). The mode classifier is not called (`skips_classifier()`), because each call is spent from the person's Plus or Pro allowance. Every code on the plan route's errors page is its own `PlanUsageError` (`Error::PlanUsage`: `usage_limit`, `not_eligible`, `plan_disabled`, `session_ended`, `unavailable`, `unsupported_request`, `refused`), carried from `StreamEvent::Error` and the HTTP body through `LlmProvider::classify_failure`, and nothing falls back to another provider. Its model list is `GET /v1/models` with the bearer (`models::list_chatgpt_models`), and its TEST is `validate::probe_chatgpt`. Neither takes a key or an address, so nothing typed into Settings reaches the route.

### Reasoning Effort

Anthropic's Messages API takes `output_config: {"effort": "low" | "medium" | "high" | "xhigh" | "max"}`; Settings exposes it for Anthropic and, on its own card, for the ChatGPT plan (`<provider>_effort` in `provider-settings.json`, `get_effort_for` / `save_provider_settings`); the ChatGPT plan provider also takes it, as the Responses API's `reasoning: {"effort"}`, and sends it only for a model whose `/v1/models` entry lists the level. `LlmConfig::effective_effort()` drops it for any provider whose `supports_effort()` is false, so OpenRouter and the chat-completions providers never receive the field. Three consequences are handled in `agent_loop.rs`:

- The classifier request never carries it: its answer is one word, and a classifier model without the parameter answers `effort` with a 400 while `classify_mode` swallows errors. It is sent with `thinking: {"type": "disabled"}` (Anthropic wire format only; the Haiku models accept it at their default effort) and `max_tokens` 256, because a model that thinks first would otherwise spend the cap before its one word and the mode would silently fall back to `general`.
- A set effort raises `max_tokens` (`Effort::min_max_tokens`), because thinking counts against it; the one-shot reply reader takes the first `text` block, not `content[0]`. With no effort set the caps are `DEFAULT_MAX_TOKENS` (a turn's step) and `PLAN_MAX_TOKENS` (the plan request), both 8192: Anthropic's 5.x models think by default whether or not an effort is sent. The 8192 goes to every provider, and OpenAI is reported to reject a request above a model's output limit, so a chat-completions body (a streamed step, the plan, the classifier, the Settings probe) is clamped to the limit `models::max_output_tokens` holds for its model; an id not in that table goes out unchanged.
- `thinking` / `redacted_thinking` blocks are kept in the assistant history and replayed first, signature intact, for as long as the turn that produced them lasts; block and delta types the client does not model are skipped. The next turn drops them (below).

### Thinking blocks and the request prefix

On Anthropic's 5.x models (Fable 5.2, Opus 5.6, Sonnet 5.6, Haiku 5.5, and the 5.5 models before them) a `thinking` block's signature is bound to the request that produced it: the top-level `system`, the `tools` set, and every message before it. Replayed under a different prefix it is a 400 `invalid_request_error` ("Invalid `signature` in `thinking` block. The block is bound to a different conversation"). The API enforces this by default for accounts created on or after 2026-08-31, and for any request that sets `thinking.block_binding.prefix_mismatch_behavior`.

edytlab changes the prefix between user turns: `system` is rebuilt every turn (the classifier's mode, matched skills, memory, the agent profile, and the session context: the head node id, the tracks, the buses and the master chain with their effects, the selection and the markers), and `tools` follows that turn's whitelist (the per-turn disabled-tools list) and, for a provider sent `ToolSet::Slim` (Ollama), the tools that turn's message names (see [Request size](#request-size-and-small-context-models)). So `run_turn` calls `Conversation::invalidate_thinking` (`crates/ai/src/conversation.rs`) once at the start of every turn, removing every `thinking` and `redacted_thinking` block from the history before the new user message is added. The docs list removing all of them as valid; the model only loses that reasoning. Text, `tool_use` and `tool_result` blocks, and their pairing, are untouched.

Within a turn nothing changes: `system` and `tools` are built once before the request loop and sent unchanged on every step, so the thinking a step produced is replayed, signature intact, with the tool results that follow it. The slim tool set and the names line it adds to `system` are chosen at that same point, once per turn and after `invalidate_thinking`, so they sit inside this rule (and a local server keeps the prompt it has processed only while they stay put). That is the one case where replaying is valid, and it holds only while that stays true: **a change that rebuilds `system` or `tools` between a turn's steps must invalidate thinking there too, and so must one that edits or removes an earlier message** (client-side compaction, trimming old tool results, rewriting a stored `tool_use` or `tool_result`), because that changes the prefix of every block after it. Anthropic's server-side compaction and context editing are documented as valid, since the check compares the conversation as it was sent. `tests/prior_turn_thinking.rs` pins both halves with a mock provider (a changed `system`, a changed tool set, and a fixed prefix inside a turn), and `tests/live_thinking_binding.rs` is the `#[ignore]`d check against the real API with the strict check switched on (`ANTHROPIC_E2E_KEY`).

Providers that do not keep thinking in the history (everything but Anthropic's own API, see `supports_effort`) have no such blocks, so this is a no-op for them. A follow-up would keep reasoning across turns with an append-only history and a frozen `system` (the session context sent in the user message or as a mid-conversation system message); it is not done.

### Progress updates

Sonnet 5.6, Opus 5.6, Sonnet 5.5 and Fable 5.2 write the short notes between tool calls ("Checking the track.") as progress updates: `thinking` blocks of their own, each with its own signature, placed just before the tool call they introduce. Their default display, `omitted`, sends those blocks empty, so on Anthropic's own API every step to one of these models asks for `thinking: {"type": "adaptive", "display": "updates"}` with the beta header `anthropic-beta: thinking-display-updates-2026-08-18` (`AnthropicWire::serialize_request`, `credential::post_json`). Under that display the reasoning blocks stay empty, so any thinking text is an update: the exchange shows it as the model's words (`TextDelta`, ending in a paragraph break) and keeps the block in the history like any other thinking block. Shorter remarks stay `text` blocks, and in the live test of 31 December every note the 5.6 models wrote was one sentence and came as text; the display is still asked for because a note longer than a sentence or two would otherwise reach the user as an empty block. Whichever block a note comes in, the words before a tool call end their paragraph (`exchange::paragraph_end`): a turn's text from all its steps is one stream and one message, so without the break the note ran straight into the reply the next step wrote ("...apply the fades.Track 0 was..."). The break is shown, not stored: the history keeps the model's own text blocks. Only a request to Anthropic's own address asks (`wire::serialize_to`): a base URL set in its place, such as a company gateway, gets no `thinking` field and no beta header, since it may not know the value or pass the header on, and would refuse every step (#1440). Haiku 5.5 writes its notes as text and is not asked; OpenRouter is not asked either, since it is not documented to pass the beta header on. Reference: [progress updates](https://platform.claude.com/docs/en/build-with-claude/thinking/progress-updates/reference).

### OpenAI Translation Layer

OpenAI uses a different request/response format. `OpenAIProvider` translates bidirectionally:

**Request** (Anthropic → OpenAI):
- System blocks → `{role: "system"}` message
- User tool_results → `{role: "tool", tool_call_id}` messages
- Assistant tool_use blocks → `tool_calls` array in `{role: "assistant"}`

**Response** (OpenAI → canonical StreamEvents):
- OpenAI streaming state is per-message (tracks block indices in a `Mutex`)
- `finish_reason` mapping: `stop` → `end_turn`, `tool_calls` → `tool_use`, `length` → `max_tokens`
- Tool call id synthesis: `call_<message_id>_<index>` when OpenAI omits the id

### Keychain Integration

```rust
// crates/ai/src/keychain/os.rs — the keychain item lives under the service "app.edytlab.desktop", account "secrets"
pub fn load_api_key(provider_id: &str) -> Option<String>        // logs an unreadable keychain, reads as None
pub fn try_load_api_key(provider_id: &str) -> Result<Option<String>, KeychainError>
pub fn save_api_key(provider_id: &str, key: &str) -> Result<Persistence, keyring::Error>   // where the save landed
pub fn delete_api_key(provider_id: &str) -> Result<(), keyring::Error>
pub fn load_active_provider() -> Option<String>
pub fn try_load_active_provider() -> Result<Option<String>, KeychainError>
pub fn save_active_provider(provider_id: &str) -> Result<Persistence, keyring::Error>
pub fn persistence() -> Persistence                              // Durable | SessionOnly { reason }
// plus load_/save_/delete_ for `base_url`, `model` and `effort`, and the ChatGPT refresh token
pub fn set_settings_dir(dir: PathBuf) -> bool                    // once, at startup; absolute path only
```

Two homes (#734, [ADR 0009](./adr/0009-settings-and-secrets-storage.md)). **Secrets** are one keychain item, account `secrets`, whose value is a JSON object from slot name to value: `<provider>_api_key` per hosted provider (`anthropic_api_key`, `openrouter_api_key`, …) and `chatgpt_refresh_token`. It is read once per process and cached; a save or a delete updates the item and the cache together under one lock, so a key save and a ChatGPT token refresh cannot lose each other. **Settings** are a JSON file, `provider-settings.json`, in the directory the app registers with `set_settings_dir` (the app config directory), written as a temporary file renamed over the old one and never holding a secret:

```json
{ "version": 1,
  "active_provider": "anthropic",
  "providers": { "anthropic": { "model": "…", "effort": "high" }, "ollama": { "base_url": "http://localhost:11434/v1" } } }
```

A save of a model, effort, base URL or the active provider makes no keychain call, and answers `Durable` (it is a file). Until `set_settings_dir` has been called every function here answers with an error (the CLI never reads the keychain, and a test registers a temporary directory).

The slot names are the keychain accounts of earlier builds (`<provider>_api_key`, `<provider>_model`, `<provider>_base_url`, `<provider>_effort`, `active_provider`, `chatgpt_refresh_token`), and the first call of a build with this layout, finding no settings file, migrates them: it reads each (the last time their macOS prompts appear), writes the `secrets` item, reads it back, writes the settings file, reads that back, and only then deletes the old items it found. The settings file is written last, so a file that is there means the migration finished. Any failure before that drops what it wrote and keeps every old item, and the process then runs on the old items exactly as the build before did (the `Legacy` layout) and tries again at the next launch. It also waits, rather than run, while the Secret Service cannot be reached (an outage would read as "nothing stored"), and when the new item could only be saved to the kernel keyring (the old items would be deleted for a copy a reboot erases). A keychain that refuses one of its reads is the caller's answer, as for any read, and the migration is asked for again at the next call.

On Linux the `keyring` crate is built with `linux-native`, `sync-secret-service` and `crypto-rust` (not `linux-native-sync-persistent`, whose builder would make the kernel-keyring entries older builds wrote unreachable). The default store is the **Secret Service** (GNOME Keyring, KWallet from Plasma 5.97/6, KeePassXC) over D-Bus with an encrypted session, so values survive a reboot (#394). The kernel keyring (`keyutils`) stays compiled for two jobs:

- **Fallback.** When no Secret Service answers (no session bus, nothing owning `org.freedesktop.secrets`), a save goes to the kernel keyring and lasts until reboot. `persistence()` reports `SessionOnly { reason }` (it looks up an account nothing writes, `persistence_probe`, so it can never raise an unlock prompt), `get_keychain_persistence` hands it to the frontend, and the app shows a banner and a note in Settings. A save falls back only after a second read confirms the service is unreachable: `keyring` words a failed `create_item` on a live service the same way, and that must fail the save rather than park the key where a reboot erases it. A read looks twice for the opposite reason: the Secret Service client gives each D-Bus call two seconds and the first call is where a service that is not running yet gets started, so a slow start looks unreachable with the key stored. With no kernel copy to return, the read asks the Secret Service once more before calling the value missing; once one read has found it unreachable on both looks, the slots read after it get one look each (startup reads eight slots, and two seconds twice each is about half a minute), until a read it answers clears that.
- **Kernel-keyring copies.** The `secrets` item goes through everything in this list; so does each per-slot item the migration reads. A value that earlier builds left in the kernel keyring is moved into the Secret Service on first read and the old copy deleted, if it is still there (same boot, within the persistent keyring's three-day expiry). A failed move keeps the old copy. A move the Secret Service refuses (locked, unlock prompt dismissed) is remembered for the rest of the process and not tried again, since each try is another prompt; the value is still read from the kernel keyring until the app restarts. The same rule settles a kernel copy that sits next to a Secret Service one. Every save to the Secret Service removes the kernel copy (and overwrites one that cannot be removed, so it never goes stale), so a kernel copy that coexists with a durable one was saved after it, while the Secret Service was briefly unreachable, and a read prefers it and moves it across. A copy equal to the durable one is just dropped, a blank one is ignored, and a kernel keyring that cannot be read changes nothing. The `save_*` functions return the `Persistence` they landed in (`SessionOnly` is a save that fell back), and the one save command (`save_provider_settings`, in `agent_settings`) passes it on in the shape `get_keychain_persistence` answers with: the writes of one save (a key, the settings and the active provider) count as session-only if any fell back, with the first reason, and a clear writes nothing and is durable. Settings shows the launch banner's words after a Save in which any write fell back, and keeps its dialog up until the person goes on.

A locked or refused store is an error, never a silent "nothing stored": `try_load_api_key` and `try_load_active_provider` return it, the `Option` loaders log it, and startup keeps the first error's reason so `has_api_key` rejects with it instead of answering `false` (which would show the first-run Welcome over a stored key). Startup also stops reading at the first refusal (locked, or an unlock prompt dismissed), since every further slot would raise the same prompt, and a key or provider save that goes through afterwards reads back the models startup skipped; and switching to a provider that needs no key reads nothing. Startup's reads run on a thread of their own, because an unlock prompt can wait on the user for as long as they like: the window comes up, `has_api_key` and the other commands that answer from or write over what the reads fill in wait for them (`Workspace::startup_reads_settled`), and the frontend says it is waiting for the keyring. A startup the keychain refused is recorded (`Workspace::keychain_refused`) until a save goes through, and MCP autostart and restart skip servers whose env or headers carry a `<keychain:slot>` reference meanwhile, with the reason on the registry. `get_active_provider`, `get_base_url_for` and `get_effort_for` reject rather than answer a default they never read, and Settings does not write a base URL or reasoning level it did not read. The agent rebuild (`rebuild_agent_from`) reads the keychain too, for the base URL and level of the provider it builds for and for the key of another provider a profile pins, so while the refusal stands it reads none of them and leaves the agent unbuilt: it cannot be built from guesses, since the stored URL may be a gateway's. `send_message` then says why instead of "call set_api_key first", and the first key or provider save that goes through lifts the refusal and builds the agent. Clearing a value removes both copies, and fails if the kernel copy cannot be removed, because the next read would move it straight back. All keychain I/O is serialized behind one lock, since the Secret Service mishandles concurrent D-Bus access. `Display` of a `keyring::Error` never carries the secret but its `Debug` can (`BadEncoding`), so errors are carried as text only.

### Model Catalogue

`crates/ai/src/models.rs` fetches the live list for every provider: Anthropic's `GET /v1/models` with the saved key (newest first; deprecated models are listed and labelled with the day they retire; retired ones are never asked for), OpenRouter's `GET /api/v1/models`, and OpenAI's, Groq's, Gemini's and Ollama's OpenAI-style models endpoint under the configured base URL. Anthropic's list is the one that cannot be assumed: with no key, or when the fetch fails (a 10 s timeout, a rejected key, an unreadable answer), `list_models_for` answers with edytlab's built-in list of the current models (`anthropic_fallback_models`) and says so, as a `Catalogue { models, source }` whose source is `Live` or `Fallback { reason }`. Settings shows "Showing edytlab's built-in list (reason)" for a fallback, and warns when the saved model is missing from a live Anthropic list (it may have been retired). The command reads the saved key when none is typed; it stays in the Rust process.

Results are cached for 10 minutes, per provider, endpoint and a hash of the key held only in memory (so a changed base URL or a rotated key fetches again), and only live lists are cached, so a fallback is never served after the key is fixed. The OpenAI list keeps the ids that chat and can hold the agent's request (it drops `gpt-4` and `gpt-3.5-turbo`, whose context is smaller than one) and sorts the newest family first, with no generation written into the order. The combo picker in Settings surfaces these alongside free-form input so new model ids work immediately.

The same file holds the one table of per-model output limits (`max_output_tokens`, applied by `clamp_max_tokens`): the OpenAI models with an output limit of 8192 or less (the `gpt-3.5-turbo` and `gpt-4-turbo` families and the `gpt-4-*-preview` snapshots at 4,096, and `gpt-4` at 8,192, which lowers nothing and is there so the figure is written down), and the Groq and Gemini models with a documented limit under it. The OpenAI rows are for models OpenAI retires (the last of them on 2026-10-23, dates in the table's doc); the dates have passed but the rows are still in the table, kept so a typed-in id of one of those models is not sent a limit it would refuse, and they can be pruned. Each figure is taken from the provider's own documentation, cited next to it; a model nobody has sourced is left out, so its requests go out as built. When the caps in `prompt.rs` are raised, check this table first.

### OAuth client

`crates/ai/src/oauth/` is a generic OAuth 2.0 and OpenID Connect client for signing in through the system browser (#474): the authorization-code flow with PKCE for a public client (no secret), redirected to a loopback listener. Nothing in it names a provider. The issuer, endpoints, client id, scopes, callback host and path, and extra parameters such as `resource` all come from the caller or from the issuer's discovery document; Sign in with ChatGPT (`crates/ai/src/chatgpt/`, below) is the layer on top, and OpenRouter may be another.

- `pkce.rs`: the S256 challenge of a verifier of 86 unreserved characters, and 256-bit `state` and `nonce`, all from the OS random generator (`ring::rand::SystemRandom`).
- `loopback.rs`: binds `127.0.0.1` (preferred port, else an ephemeral one) before the caller's `open_url` opens the browser, without `SO_REUSEADDR`, and with `SO_EXCLUSIVEADDRUSE` on Windows. The redirect URI names `127.0.0.1`, never `localhost`, which also resolves to `::1`, an address the listener does not hold. It accepts one `GET` of the configured path with a `Host` header naming the bound host and port and this attempt's `state`; anything else gets a 404 or 400 and it keeps waiting, until a five-minute timeout or a `CancelHandle`. That includes a wrong or missing `state` (any web page can make the browser request the callback URL, so such a request must not end the sign-in) and a request whose `Sec-Fetch-Mode` is not `navigate`. `state` is compared in constant time and checked before anything else; with the right `state`, `access_denied` is its own error. The browser gets a fixed page that echoes nothing, with `Cache-Control: no-store` and no CORS headers. Without `SO_REUSEADDR` the preferred port stays taken for about a minute after an attempt (TIME_WAIT), so a quick retry gets an ephemeral port: callers use the port the listener reports. `Callback::check_issuer` applies RFC 9207's `iss` check before the code is exchanged. The wait holds nothing that is not `Send`, so it can run on a spawned task or in a Tauri async command.
- `oidc.rs`: discovery (its `issuer` must match, and an `https` issuer may not name a plain-`http` endpoint), a JWKS cache with one rate-limited refetch for an unknown `kid`, and ID-token verification: RS256 only (with `ring`, 2048-bit keys or larger), no `crit` header, exact `iss`, `aud` exactly the client id, `exp`, `nbf` and `iat` with 60 s of skew, and every claim typed strictly so a wrong JSON type fails rather than skips a check. A sign-in's ID token must carry the attempt's `nonce`; one from a refresh response is checked against the original instead (OpenID Connect Core §12.2: same `iss`, `sub` and `aud`, no new nonce).
- `token.rs`: the code exchange, refresh and revocation as form POSTs, with typed success and error bodies. A success must be a `Bearer` token, `expires_in` is capped at a day, and an error body's text is cut short and stripped of control characters. An error code is read from RFC 6749's `"error": "<code>"` or from the wrapped `"error": {"code": ...}` that Codex CLI also reads from OpenAI's auth server.

Tokens, codes and the verifier are `SecretString`: `Debug` prints `<redacted>`, and it has no `Display`, `Serialize` or `PartialEq`, so it cannot reach a log, an error or an IPC reply, or be compared in variable time; a test fails to compile if it, or another type holding a secret, gains one. The HTTP client never follows redirects (a 307 would resend the form, refresh token included), caps what it reads, and sends only to `https` or a loopback address; the authorization URL handed to the browser is held to the same rule.

### ChatGPT session

`crates/ai/src/chatgpt/` is Sign in with ChatGPT for ChatGPT plan usage (#474; the protocol is §3 of `docs/specs/2026-10-10-chatgpt-subscription-sign-in.md`), built on the OAuth client. It has no Tauri dependency. The `chatgpt` provider (`provider.rs`, `errors.rs`) sends the agent's requests with its bearer; the desktop's `chatgpt_*` commands (`chatgpt_status`, `chatgpt_sign_in`, `chatgpt_sign_out`, …) drive the sign-in.

- `spec.rs`: the protocol's constants and rules. The scopes, `resource`, `agent_name_hint` on a first registration only, the `urn:uuid` host ID on every request, `login_hint` (never `id_token_hint`) on a returning sign-in, and `prompt=consent` only to turn plan usage back on. The callback rules: a registration's callback must hand back an issued client id (never `dynamic_agent_client`), and a returning sign-in's may not name another. Plan usage needs `chatgpt.tokens.use.direct` in the token response's granted scopes. A failed refresh is temporary when its status is a 5xx, 429 or 408 (whatever code the body carries), or the network failed; unusable on a 4xx carrying `invalid_grant`, `invalid_refresh_token`, `token_expired`, `refresh_token_expired`, `refresh_token_invalidated` or `refresh_token_reused`; and refused for any other reason (`invalid_client` and the like).
- `store.rs`: `registration.json` in `<app config dir>/chatgpt/` holds the host ID and one record per issued client (issuer, verified `sub`, email, granted scopes, the claims a refreshed ID token is compared with, `saved_at`, `signed_out`). No token is in it. It is written atomically (a new file renamed over the old), `0600` in a `0700` directory on Unix (an existing directory is narrowed to `0700`, a symlinked one refused), and survives a reboot even where the keychain does not. One that does not parse is set aside as `registration.json.corrupt`. The refresh token sits behind the `RefreshTokenStore` trait, which the desktop app implements over the keychain slot `chatgpt_refresh_token` (an entry of the `secrets` item); its calls must return in bounded time, since the session holds its refresh lock while they run, so an implementation fails rather than waiting on an unlock prompt. Access tokens live in memory only, and ID tokens are not kept once verified.
- `session.rs`: `ChatGptSession`. `sign_in` saves the host ID before the first attempt and the issued client id before the code is exchanged, checks RFC 9207's `iss` when discovery promises it, verifies the ID token with `aud` the issued client id, and on a returning sign-in requires the saved account's `sub`; the session in use changes only once all of that holds, `registration.json` is written before the refresh token, and tokens it refuses are revoked. A returning sign-in, signed out or not, reuses the saved account's client; `SignInIntent::AnotherAccount` registers a new one for a different account, and if another account is still signed in, its record is marked signed out and its refresh token revoked in the same step, since the keychain has one slot. `bearer()` hands out the access token, refreshing within five minutes of expiry but not before `earliest_refresh_at` while the token is valid. Refresh is single-flight in the process (a `tokio::sync::Mutex`) and across processes (a `std::fs::File` lock on `refresh.lock`, which falls back to one process-wide lock per session directory, with a warning, where the file system has no locks). Under the lock, on every refresh, it re-reads the refresh token and `registration.json`: a token another window wrote is taken with the account as the registration now has it, and if the registration says signed out or names another client, this window's session ends in memory and nothing is deleted. The refresh, the end of a sign-in and sign-out run on tasks of their own, so a caller that stops waiting cannot leave a rotated token unsaved. The rotated refresh token is saved before the new access token is handed out; a store that refuses it (`TooLong` on Windows' Credential Manager, or a locked keychain) leaves the session in memory, and the status says so. An unusable refresh token ends the session and is removed from the store only if it is still the one there; a temporary failure keeps every credential and backs off (15 s, doubling to 5 min). `sign_out` signs the account out from any window: under the lock it takes the stored refresh token (whatever this window's state), clears it and marks the account signed out, keeping the registration and the host ID; then, with the lock let go, it revokes that token at the discovery document's `revocation_endpoint`, which must be on the issuer's origin, retrying a network failure or a 5xx, and reports whether the revocation was confirmed. A keychain it cannot read is reported as an unconfirmed revocation, and the token it holds is left for a later sign-out to revoke. A `registration.json` that does not parse is set aside only under the lock.

Tokens go only to the issuer: `Endpoints` has one constructor in the app, `Endpoints::production()` (`https://auth.openai.com`, with the documented `/api/accounts/authorize` and `/api/accounts/oauth/token`). Tests point the session at a mock issuer with `Endpoints::loopback_for_tests`, which exists only with the crate's `test-endpoints` feature and accepts only a loopback address. Only `ai`'s dev-dependency on itself turns the feature on, so no build of the desktop app or the CLI has it.

### ChatGPT in the desktop

`crates/app-core/src/chatgpt.rs` is the app's side of the session (#474 PR 5). One `ChatGptSession` is opened at startup over `<app config dir>/chatgpt`, with a `RefreshTokenStore` on the keychain slot `chatgpt_refresh_token` (an entry of the `secrets` item) (`KeychainTokenStore`: the same plumbing as the API keys, so the Linux kernel-keyring fallback is reported as not persistent and a startup the keychain refused is not read through). Six commands, none of which returns a token or a path: `chatgpt_status`, `chatgpt_sign_in`, `chatgpt_cancel_sign_in`, `chatgpt_sign_out`, `chatgpt_forget_registration` and `chatgpt_take_pending_message`. The system browser is opened from Rust (`tauri-plugin-opener`'s `open_url`, not registered as a plugin, so the window has no opener command and the CSP is unchanged). Every change of the status goes out on `chatgpt://status`.

The agent is built on the session only while it is signed in (`save_provider_settings`, `provider_is_configured` and `rebuild_agent_from`, all in `agent_settings`, ask), and the agent's `ChatGptProvider` is the agent's alone: Test and the model list run on a copy made from what the app remembers, and what they learn (the tool rung, the reasoning levels) reaches the agent at the next turn boundary and the next agent built. A turn that ends because the session did is reported as `[plan-usage code=session_ended] ...` (every `PlanUsageError::code()` has that form) and its message is kept for the Continue card.

### Constants

```rust
pub const DEFAULT_MODEL: &str = "claude-sonnet-5-6";
pub const CLASSIFIER_MODEL: &str = "claude-haiku-5-5";
pub const MAX_TOOL_CALLS_PER_TURN: usize = 20;
```

No effort is sent until the user picks one, so the default model works at its own default, which is `medium` for Sonnet 5.6, Opus 5.6 and Haiku 5.5 ([effort](https://platform.claude.com/docs/en/build-with-claude/effort)). The live test of 31 December chose it on purpose: at medium Sonnet 5.6 made the same tool calls with the same result as at high, for about 8% less and 1.5 s sooner a turn.

---

## 5. Tool Dispatch System

### Tool Trait

```rust
// crates/tools/src/dispatcher.rs

pub trait Tool: Send + Sync {
    fn name(&self) -> &'static str;
    /// `{ "name", "description", "input_schema" }` — the Anthropic tool shape.
    fn schema(&self) -> Value;
    /// Can a call change anything the user owns? Defaults to `true`, so a new
    /// tool is held for approval under Plan first until marked read-only.
    fn mutates(&self) -> bool { true }
    /// May this tool run without the store lock held (#421)? Defaults to `false`:
    /// a new tool runs under the locks until someone opts it in.
    fn runs_off_the_lock(&self) -> bool { false }
    /// Called with `args` already validated against `input_schema`.
    fn invoke(&self, args: Value, ctx: &mut ToolContext) -> Result<ToolResult>;
}

pub struct ToolContext<'a> {
    pub store:         &'a mut session::Store,
    pub user_message:  &'a str,
    pub clipboard:     &'a mut Option<crate::Clipboard>,
    pub allowed_tools: Option<&'a HashSet<String>>,  // the turn's whitelist, None = all
}

impl ToolDispatcher {
    pub fn new() -> Self                    // empty
    pub fn default_dispatcher() -> Self     // registers all 115 built-in tools
    pub fn register(&mut self, tool: Box<dyn Tool>)
    pub fn unregister_prefix(&mut self, prefix: &str) -> usize  // MCP `<server>__` tools
    pub fn tool_schemas(&self) -> Value     // sent to the LLM
    pub fn would_mutate(&self, name: &str, args: &Value, allowed: Option<&HashSet<String>>) -> bool
    pub fn invoke(&self, name: &str, args: Value, ctx: &mut ToolContext) -> Result<ToolResult>
    // `invoke` is these two in a row. The split lets a caller admit a call under the
    // dispatcher's lock and run it after dropping it:
    pub fn prepare(&self, name: &str, args: &Value, allowed: Option<&HashSet<String>>) -> Result<Prepared>
    pub fn run(prepared: &Prepared, args: Value, ctx: &mut ToolContext) -> Result<ToolResult>
}
```

### Off-lock tools

The agent calls `tools::Shared::dispatch` (`crates/tools/src/shared.rs`), not `invoke`. It admits the call under the dispatcher's lock, alone, and drops that lock. Then:

- A tool that does not say `runs_off_the_lock` takes the store and clipboard locks, in that order, for the whole call. This is what every tool did before. A render inside it is serialised by a `RenderPermit` taken around the renderer call only ([ADR 0011](./adr/0011-render-permit.md)), not by a lock the call holds.
- A tool that does is run on a **staged** store handle with no lock held and an empty clipboard. Its appends stay in memory. Then the store's lock is taken for `Store::commit`:
  - **Published**: the head did not move, so its nodes are written and the result is returned.
  - **Conflict**: the head moved while the tool ran, which means the user edited (a marker, a fader, an undo, a clip move). That edit is kept. The tool's work is thrown away and the tool is run again on the new head, so its node parents off the user's, unless the edit changed what the call's arguments mean (below). The tool runs off the lock at most `OFF_LOCK_ATTEMPTS` (2) times, the first run and one re-run. If both lose, it runs once under the locks, so it always finishes.
- A read-only tool stages nothing, so it never conflicts and is never re-run.

`Shared::dispatch` also says where the call left the head (`Dispatched::moved_head`, #594), and the agent loop sends `agent://node-created` with that head only when it is set. A locked run reads the store's head before and after the tool, under the lock; an off-lock run reads its staged handle's head before and after, and reports it once the commit has published it. So the event names the head the store is on, never a tool's `node_id` (`name_node` returns the node it labelled, and `apply_diff` and `apply_recipe` return none though they move the head), a tool that moves the head several times is reported once, one that moves it and then fails is still reported, and a user's edit that lands while an off-lock tool runs is not reported as the agent's.

Which tools run off the lock is pinned by name in `crates/tools/tests/off_lock_tools.rs`: the pure audio edits, `load`, `mix_to_new_track`, the three signal generators, and the analysis tools, among them `select_region` and `duck_under_speech`, which with `voice_tracks` decode and scan every clip of the voice tracks (#570). That test also scans each opted-in tool's source, and the helper files they share (`util.rs`, `speech_detect.rs`, `ducking.rs`, `generated_audio.rs`), with comments and literals blanked, `#[cfg(test)]` items skipped and the rest of the file read, for what a staged run cannot do (clipboard, nested dispatchers, history rewrites, `progress`, `rederive`, `materialize`, recipes, sweeps), and allows only the `crate::` modules (and the `super::` paths that name the same ones) it has been told are safe to reach, so a helper in another file does not slip through. One spelling in one file is allowed by name (`ALLOWED`): `select_region`'s `crate::progress::report(`, which sends the selection to the window. It appends nothing, so it is never run again and reports once, and the progress sink takes no lock. The scan reads text, so it also finds the spellings that hide a second `Store` (`type S = Store;`, `<Store>::open`, a `use` group rustfmt wraps onto several lines), but not a path put together by a macro; review is the guard for that.

**A re-run must mean what the first run meant.** A call names a track by its position (`track: 1`) and a time by its seconds, as the model saw them. Before this change a user's edit waited for the tool, so the tool always ran on the session the model had seen. Off the lock the edit can land first, and running the same arguments on the new head would edit another track and report success: with the tracks `[drums, vocals, bass]`, `time_stretch {track: 1}` (vocals) loses to the user removing drums, and the re-run on `[vocals, bass]` would stretch bass. Undoing a `remove_track` while the tool runs does the same the other way, and a clip dragged on the target track makes `fade`'s seconds land on other audio. So `Shared::dispatch` remembers, for a call that names tracks (`tools::shared::addressed_tracks`: any top-level argument with `track` in its name that holds a whole number or a list of them, and nothing else: `off_lock_tools.rs` rejects an opted-in tool that names a track inside an object or a list of objects, or in an integer whose name lacks `track`, at any depth of its schema), each named track's id and clips as they were at the head its first run began on. A later run, the re-run or the locked run, starts only if every named position still holds that track with those clips. If not, nothing is applied and the call returns a `ToolResult::Error` that says what changed, where each track the call named is now if it is still in the session (`"vocals" is now track 0`, so the model does not send the same position again), and lists the tracks as they are now, for the model to read and call again; the user's edit is kept. An edit elsewhere does not stop a re-run: a marker, a fader, a track added or removed after the named one, a clip moved on another track. A call that names no track (`load`) is always re-run. The check is about the tracks a call names, and one off-lock tool also edits tracks it does not: with sync-lock on, `insert_silence` opens its gap on every other track, shifting their clips after `at` later by the same time (each track counts it in its own clip frames, #673) and splitting a clip that straddles it, so the tracks stay aligned. That is safe to run again. The shift is made on the head the run lands on, to whatever clips the other tracks have by then, so it can only keep them aligned, and the track it names is checked like any other. It is the only such tool on the list (`cut_range`, the other sync-lock edit, is not off the lock); a tool that opts in and edits a track it does not name must make the same argument. Clips are compared whole, so a user who edits the very track the agent is working on, during the seconds a tool takes, makes the agent call again instead of getting a wrong edit.

The derived-audio sweep waits while a staged handle is alive (`Store::staged_in_flight`), a count kept per project folder and shared by every `Store` opened on it in the process, whatever the spelling of the folder (opening a project builds a new `Store`, and the reclaimer reads through one of its own, so a count per `Store` would read zero for exactly the sweeps that can run mid-tool), because the output of an off-lock tool is named by no node until it commits (rule 0 in `crates/tools/src/reclaim.rs`). `compact_session` refuses to apply for as long, and Save As keeps a handle that writes nothing while it copies a project's audio, so that nothing its copied nodes name is deleted under it (#571). Files written under `derived/` by a run that lost the race are orphans, and the next sweep removes them. (`mix_to_new_track` writes to `<project>/generated/`, which nothing sweeps, so a run of it that loses the race to an edit that changes the mix leaves its render there.) The WAVs these tools write under a content hash are written to a temporary name and renamed into place, so a name that exists is always a whole file. A folder has one live `Store` (#501, #534, #566), and the rule is enforced by `session`, not by each caller. Opening a project that has a live `Store` reads the folder again into that `Store` (`Store::reread_into`, in place under the lock) rather than building a second one, so the agent mid-turn and the window stay one writer behind one lock. "Live" is any store something still holds, not only the one the window has open: the registry (`crates/session/src/live.rs`) maps each folder to a weak handle, so opening A, then B, then A again during a turn on A finds the store the turn holds. Folders are told apart by identity (`FolderId`: device and inode on unix; on Windows the volume serial number and the 128-bit file id from `GetFileInformationByHandleEx`/`FileIdInfo`, because the 64-bit file index is not guaranteed unique on ReFS, which Dev Drive uses), never by path, so `Music` and `music` on a case-insensitive disk, or two paths to one folder through a bind mount, are one folder; the in-flight count above is keyed by the same identity. The first store on a folder keeps a handle on it open while any store lives (the pin), so the identity cannot be reused by a new folder. Two costs of that, accepted: a project that is open holds its folder open, so the volume it is on cannot be ejected or unmounted until the project is closed or another is opened (and a store a turn still holds keeps it open past that), and a folder that cannot be opened for reading fails to open as a project (`identify` failing is an `Error::Io` for the open, where before only `.audiograph/` had to be usable). The registry owns nothing (a store nobody holds is gone, and its entry is pruned). Its lock is a leaf: nothing is taken while it is held and no store is dropped under it (what a lookup upgrades is kept and dropped after the guard), but it may be taken while a store lock is held, as `batch_apply` and the replay in `tools::rederive` do from inside a tool; that cannot deadlock, because the registry never waits for anything under its lock.

A path can come to name another folder while a store is open on the old one, because the store writes by path: the project is restored from a backup over itself, or trashed and made again. The new folder has a new identity, so a store opened on it would start with nothing in flight beside the old store's, and the old store's off-lock tool could have a file swept from under it by the new store's open sweep. Each store therefore registers the canonical path it reads its folder through and keeps it while it lives (the path moves when the project folder is renamed and the store is read again through the new name, `Store::reread_into`; a staged edit keeps the path it started with, since that is what it writes through), and a write open (shared, private or raw) of a path that a live store of a *different* folder writes through fails with `Error::FolderReplaced` until that store is gone. A path nothing writes through any more is free: a new project can be made at the name a renamed one used to have. When the only holders of the old store are the window's and the idle agent's, `open_project_with` lets them go (`release_replaced_project`: the agent's lock is free, no staged edit is in flight, and the handle count is exactly the window's, the agent's and the caller's) and opens the path as the new folder; when a turn, a staged edit or a command holds it, the open is refused and the user is told to wait for the assistant's turn to end and open the project again.

There are four ways to open a store. `Store::open_shared` is the project the window has and the agent works in: it returns the live `LiveStore` or builds and registers one, and `open_project::set_open_project` accepts nothing else, because a `LiveStore` can only be made by the registry. `Store::open_private` is for code that writes to a folder of its own (`batch_apply`'s per-file projects): it fails with `Error::AlreadyOpen` when the folder has a live store, shared or private, and it holds a claim for as long as it lives, so the folder cannot be opened shared meanwhile. `batch_apply` therefore refuses, before it starts, a run whose `<output_dir>/<file name>` is a project that is open, and asks for another `output_dir`. `Store::open_read_only` is a reader that refuses every write (`Error::ReadOnly`) and so can sit beside a live store: the reclaimer plans its sweep on one. The raw `Store::open` consults no live store and is for a folder only the caller can reach (tests). What keeps it out of shipped code is two things, and neither is the whole: it exists only in `session`'s test build and under its `raw-open` feature, which the crates that use it in tests enable in `[dev-dependencies]` only, so a plain `cargo build` or `cargo check` of a crate that calls it does not compile; and `crates/session/tests/no_unregistered_open.rs` lexes the source of every crate and app and fails on a raw open outside items marked `#[cfg(test)]` (brace-matched, so a `#[cfg(test)]` helper hides that helper and nothing after it). Cargo unifies a dev-dependency's features into a crate's own code whenever the dev-dependency is built, which `cargo test` and `cargo clippy --all-targets` (the CI steps) do, so there the test is what fails and the feature fails only a release build. A raw open reached through a name that is not `Store` (a macro, a trait object) is seen by neither. A live store keeps the spelling of the folder it was made with, so a re-read goes through that spelling to keep a staged edit committable, unless the spelling no longer reaches the folder (a symlink removed since): then the folder is read through the spelling the open was given, into the same store, and an edit staged under the old one is refused at its commit. The open sweeps with that store's lock held, because a tool takes the lock to stage, so none can stage between the sweep's in-flight check and its deletes.

### The Tools

There are 115, registered in `ToolDispatcher::default_dispatcher()` with their implementations under `crates/tools/src/tool/`. The full list, with every parameter, is [tools-reference.md](./tools-reference.md) — generated from the registry, so it cannot drift from what the agent can call.

`separate_stems` (Demucs, [#385](https://github.com/laadtushar/edytlab/issues/385)) runs HT-Demucs on this computer once the user has downloaded the stem model with the Stem model row in Settings → Account (or a developer points `DEMUCS_MODEL_PATH` at it) and returns the paths of four stem WAVs; the agent `load`s the ones it wants. `transcribe` (Whisper, [#384](https://github.com/laadtushar/edytlab/issues/384)) runs the speech model on this computer once the user has downloaded it in Settings → Account (see "Whisper (Transcription)" below), and `cut_words`, `remove_fillers` and the `text` mode of `select_region` work from the transcript it makes. `duck_under_speech` and `select_region`'s `speech_passage` do not need one: with no transcript they key on a voice track's audio (`voice_tracks`, found by `speech_detect.rs` from voiced sound, not level, and joined into passages by the same rule in both). A phrase needs the words, so `select_region` refuses `voice_tracks` with `text`.

### Tool Input/Output Contract

All tools:
- Receive validated `serde_json::Value` input (dispatcher validates against schema before dispatch)
- Return `ToolResult::Ok(Value)` or `ToolResult::Error(String)` — never panics
- Mutate state only through `ToolContext` — no global side effects
- Append a new `SessionNode` to the store when the session state changes (non-destructive)

---

## 6. Session Graph (DAG)

### Data Model

```rust
// crates/session/src/node.rs
pub struct SessionNode {
    pub id:         NodeId,          // blake3 hash of serialized state
    pub parent:     Option<NodeId>,  // None for root nodes
    pub created_at: DateTime<Utc>,
    pub label:      Option<String>,  // Human-readable (from name_node tool)
    pub reasoning:  Option<String>,  // Agent-provided justification
    pub state:      SessionState,
    pub op:         Option<NodeOp>,  // tool + parameters that made it, when known
}

// crates/session/src/state.rs
pub struct SessionState {
    pub tracks:         Vec<Track>,
    pub bus_routing:    BusGraph,
    pub master_chain:   Vec<EffectInstance>,
    pub tempo_map:      TempoMap,
    pub key_map:        Option<KeyMap>,
    pub transcript:     Option<Transcript>,
    pub sample_rate:    u32,
    pub length_samples: u64,        // session frames (sample_rate), not clip frames (#678)
    pub annotations:    Vec<Annotation>,
    pub sync_lock:      bool,
}

pub struct Track {
    pub id:       TrackId,
    pub name:     String,
    pub clips:    Vec<Clip>,
    pub gain_db:  f32,
    pub pan:      f32,
    pub muted:    bool,
    pub soloed:   bool,
    pub effects:  Vec<EffectInstance>,
    pub sends:    Vec<Send>,
}

pub struct Clip {
    pub source_path:           PathBuf,   // never modified
    pub start_in_track:        u64,       // frames, at the source's own rate
    pub source_offset:         u64,       // frames
    pub length:                u64,       // frames
    pub content_hash:          Option<[u8; 32]>,
    pub time_stretch_factor:   Option<f32>,
    pub pitch_shift_semitones: Option<f32>,
    pub beat_grid:             Option<Vec<f32>>,
    pub volume_envelope:       Vec<EnvelopePoint>, // frames from the clip's start, at the source's own rate
    pub volume_envelope_frames: EnvelopeFrames,   // Source for every new envelope; Project (default, not stored) for one saved before #677
}
```

### Store Operations

```rust
// crates/session/src/store.rs
impl Store {
    // The openers (#566): the registry in `session::live` knows every store still alive. The ones that write create <project_dir>/.audiograph/ if absent.
    pub fn open_shared(project_dir: &Path) -> Result<LiveStore>   // the project the window has: finds or builds the one live store
    pub fn open_private(project_dir: &Path) -> Result<Store>      // a folder of the code's own (`batch_apply`); AlreadyOpen if a store is live there
    pub fn open_read_only(project_dir: &Path) -> Result<Store>    // a reader that refuses every write (the reclaimer's planner)
    pub fn open(project_dir: &Path) -> Result<Self>               // raw, asks the registry nothing: tests and the `raw-open` feature only
    pub fn head(&self) -> Option<NodeId>             // Current node pointer
    pub fn set_head(&mut self, id: NodeId) -> Result<()>
    pub fn get(&self, id: NodeId) -> Result<SessionNode>
    pub fn append(&mut self, node: SessionNode) -> Result<NodeId>  // parent := head, id := hash(state)
    pub fn list_nodes(&self) -> Result<Vec<SessionNode>>
    pub fn annotations_for(&self, head: NodeId) -> Result<Vec<Annotation>>
    pub fn diff(&self, a: NodeId, b: NodeId) -> Result<SessionDiff>
    pub fn fork(&mut self, parent: NodeId) -> Result<NodeId>
    pub fn merge(&mut self, a: NodeId, b: NodeId) -> Result<NodeId>
    pub fn revert_to(&mut self, target: NodeId) -> Result<NodeId>  // lands on target itself (ids hash state); history is kept
    pub fn set_label(&mut self, id: NodeId, label: Option<String>) -> Result<()>
    pub fn stage(&self) -> Result<Store>             // a handle for a tool that runs off the lock (#421)
    pub fn commit(&mut self, staged: Store) -> Result<Commit>  // Published, or Conflict if the head moved
    pub fn staged_in_flight(&self) -> usize          // staged handles alive; the sweep waits while > 0
}
```

A **staged** handle (`Store::stage`) is how a long tool runs without holding the store's lock. It starts at the shared head, reads node files from disk, and keeps its `append`s (and the `set_op` on them) in memory. It refuses everything that rewrites history: `set_head`, `set_label`, `remove_node`, `detach_parent`, `append_branches`, so `fork`. `Store::commit`, under the lock, writes the staged nodes and then the head file only if the shared head is still the one the handle started at. Node ids hash state alone, so that is an exact comparison, and a head that moved away and came back is no conflict. On `Conflict` nothing is written. See [Off-lock tools](#off-lock-tools).

### DAG Operations

```
head → N3 → N2 → N1 → root

Fork:
head → N3 ──────────────── (existing branch)
             └→ N4 → N5   (forked branch — new head)

Revert:
  set_head(N2)  →  head now points to N2, N3/N4/N5 still exist (no deletion)

A/B Compare:
  prepare_compare(A, B) renders both into .audiograph/previews/, held until end_compare
  accept_b(B) moves head to B
```

### Undo and redo

A node's id is the hash of its state alone, so an edit that returns to an earlier state (mute, then unmute) lands on a node that already exists, and that node keeps the parent it had the first time it was reached (`Store::append` skips the write; pinned by `a_state_reached_again_keeps_its_first_parent`). The graph does not record the route the user took, so undo cannot follow `parent` (#398).

The frontend keeps the path instead: `apps/desktop/src/lib/headTrail.ts`, held by `useSession`, is one reducer for the head, the undo trail and the redo list. Every head move in the frontend goes through it: `useSessionHead` owns the head and the path (`setHeadLocal` for a head that moved on, `resetHead` for a different project), and only `useSession` imports it, so the head moves from `edit`, `move` and `agent://node-created` alone (`sessionBoundary.test.ts`); a new head clears redo. Undo goes to the last head on the trail and asks the node for its `parent` only once the trail is spent. The History graph draws the path over the parent edges.

**Where the rule lives (#568).** The store keeps the file (`trail.json`, below) and the window keeps the rule (`headTrail.ts`). Nothing else decides undo: the CLI has none, the agent's "undo" is `revert_to`, which the window records as an ordinary step, and the browser plan (#389) reuses this UI and its reducer. Moving the rule into the store would take two or three PRs, put a file write and sync into every edit (which #521 avoided), and leave the browser tests unable to check it, because the e2e fake backend gives fixed answers. It moves when one of these arrives: a client that does not run this UI (undo in the CLI, a native app, an MCP server), two tabs or users on one project, an agent tool that undoes along the path, or another bug where the window and the store disagree about the head after #594.

The History graph's "Set as head" is one of those moves. `GraphView` hands the choice to App (`onSetHead`), which sends the move `{ kind: "setHead" }` to `useSession`: it calls `set_head_to` and then records the step, so undo returns from the jump (#453). A plain click on a bubble is not one: it previews the node (its mix is rendered and the bubble is marked with a dashed outline, the status bar says `previewing …`) and leaves `head`, the trail and the saved path alone, because the store did not move (#522). The preview is `useGraphPreview` in App, apart from `useSession`'s head, and it ends on any head move; the head ring stays on the head. `set_head_to` emits no event of its own, so the views of session state do not wait to be told: every `edit` and `move` asks for the reads it can change again when it settles, from the table in `lib/sessionCommands.ts` (a head move: the track list, the History graph, the label lane, the transcript; naming a node: the graph), and so does `agent://node-created`. The graph is also read again when the agent's turn ends (`agent://done`: `name_node` sets a label and moves no head, so no `node-created` follows) and when `forgetRemoved` runs, which a compaction's end and a refused undo or redo both do (`compact_session` deletes nodes and makes none); the labels when `marker-changed` arrives. The sync-lock toggle still re-reads when `head` changes. The render-warnings notice (`useRenderWarnings`) is a query per node on screen, whose answer never changes. A preview click is none of these (#602).

The path is kept with the project, so it survives a restart (#453). It is `<project-dir>/.audiograph/trail.json` (`session::trail`), beside `head`, not in `view.json`: the view is disposable by design, and losing the path makes undo skip steps. The file holds `{ head, trail, redo }`, each list bounded to the last 500 heads (`MAX_TRAIL`, the same bound the reducer keeps).

- **Saving.** After every move that changes the path (an edit, an agent step, Set as head, undo, redo) `useSession` hands the whole path to `save_head_trail`. The save is not a turn in the session's line of edits (`useSession`, #498): it writes and syncs a file, and no edit waits for the disk. `lib/trailWriter.ts` keeps at most one save in flight and lets the newest replace any waiting, so a slow disk cannot leave an older path in the file after a newer one. The file is written to a temporary file in the same directory and renamed over `trail.json`, as the head file is, so a reader sees the old file or the new one. Opening a project is not a move and saves nothing; a different project drops a save still waiting for the one left.
- **Reading.** `get_head_trail` runs as a project opens: at launch (`useSession`, beside `get_session_head`) and in `restoreView` for every project opened after (`useSession`'s `move({ kind: "open" })` resets the head with it). A missing, unreadable or corrupt file is an empty path, never an error, and never stops a project opening. The backend drops ids that are not node ids and entries naming nodes the project no longer has, so a path read as a project opens names no node a compaction removed. That covers the file, not the path the window holds while the project is open: the next bullet does.
- **After a compaction (#595).** `compact_session` deletes every node off the head's chain and the chain's tail past `keep_last`, and the window's path can name some of them: the redo list, and a step that returned to an earlier state (mute, then unmute, leaves the mute off the chain). When the agent's `compact_session` call ends, `useSession` asks the store which nodes it has (`get_graph`), drops the entries naming the others (the reducer's `drop`: the path closes up over them, as a read does) and saves the path, in the session's line, so an undo pressed meanwhile waits for it. Undo and redo also skip a step the store refuses when its list of nodes no longer has it, which covers a compaction the window did not hear of (one run from the CLI): the step is dropped and the next one tried. Whether a node is gone is read from that list, never from the error's text, and any other refusal is shown with the step kept. The compaction does not rewrite `trail.json` itself: the window is its one writer (`lib/trailWriter.ts`), a second writer would race the window's saves, and a read drops the removed nodes anyway.
- **When it applies.** The reducer takes the saved path only if it ends at the head the project opened on (`restore`, and `saved` of `reset`). A path that ends elsewhere (the last save was lost to a crash, another client moved the store) is not the way to this head and is ignored: undo then steps back through each node's `parent`, as it did before the path was kept, which is right unless the history revisited a state. An edit made before the saved path was read wins over it.
- **Which project.** The save goes to the project that is open when the command runs, and it is dropped unless its head is a node of that project, so a save sent for the project just left cannot put its path in the next one. Save As copies `trail.json` with the rest of `.audiograph/`.

### Storage Format

Nodes are stored as content-addressed JSON files under `<project-dir>/.audiograph/` (`session::STORE_DIR`; layout documented in `crates/session/src/store.rs`):
```
<project-dir>/
  project.json     # project metadata (name, notes, export tags), beside the store
  generated/       # audio the tools generate (mix_to_new_track, generate_tone, generate_noise); no sweep touches it
  .audiograph/
    nodes/
      <hex[0..2]>/<blake3-hex>.json   # sharded by the first two hex chars
    head           # plain text: current NodeId
    trail.json     # the path taken to the head, which undo follows
    view.json      # where you were: head, zoom, selection, playhead
    derived/       # audio written by destructive edits, named by content hash
    clipboard/     # copy_region blobs
    previews/      # cached preview renders, keyed by node id (a ranged render by node id and range)
    auditions/     # cached audition_effect excerpts, keyed by content
```

A clip does not name a cache entry. `derived/` and `clipboard/` hold the project's own audio, and a clip may name a file in either; everything else under `.audiograph/` is a cache or a record, and `previews/` and `auditions/` evict their oldest entries to stay under a cap. So `load` of a WAV from any of them copies it into `derived/` instead of naming it where it lies (#580): the file's own bytes, under the name a transcode of the same audio would take, so loading the same audio twice stores it once. A WAV from anywhere else is still named in place, which is what keeps a render of an untouched track the source's own bytes.

The one thing eviction leaves alone is an entry being read again: the A/B bar loads a side from its file on every switch, so `prepare_compare` holds both sides' entries in `previews/` (`PreviewCache::hold`) until `end_compare` or the next compare (#575). The cap is on the entries nobody holds. A held entry is outside it, so a long session whose two sides do not fit in the cap together (an hour-long mix) can still be compared, and a render made while the bar is open evicts only unheld entries to fit; the one refusal is still a render bigger than the cap on its own. One compare is open at a time, so that is one pair. The window holds the mix it plays the same way (#607): the transport streams the file, reading it again as it plays and whenever the timeline mounts (the timeline stays mounted behind the Graph and Transcript tabs since #1458; before that, every switch back loaded it again), and an entry the agent's renders had evicted meanwhile was a "Could not load the mix" for the mix the user was just playing. `render_preview`, the window's render for Play, Preview and a graph preview, holds the entry it returns (`Workspace::window_mix`, `window_mix.rs`), and the next one replaces the hold, as does a project change; the agent's tools render with no hold and never touch the slot. So `previews/` is bounded by the cap plus one pair plus the window's one mix. A mix gone anyway (a cache cleared by hand) is asked for again by the timeline that finds it missing, once for each path. Dropping the last hold on an entry evicts the cache back under its cap there and then, so once the bar closes the pair counts again and is usually what goes, being the least recently used.
That is also why nothing that frees disk deletes outside `derived/`. The history sweep (`reclaim::sweep`) and the orphan sweep when a project opens (`reclaim::sweep_orphans`) work in `derived/` only, and so does `compact_session` (#589, #593): a pruned node can name the user's own recording where it lies, so `plan_compaction` lists only the files that resolve, as canonical paths, inside `.audiograph/derived/` (so `..` and a symlink cannot lead out), and `apply_compaction` checks each one again before it deletes it, leaving any other path in place and counting it in `kept_files`. A loaded file loses the undo steps that named it, never the file. Clipboard blobs and cached previews are not compaction's to delete either.

Annotations (markers, regions, labels) are part of `SessionState`, so they live inside each node's JSON rather than in a directory of their own.

The label lane (`LabelLane`, below the tracks) edits them directly: double-click the lane to add a label, typing its name in a box where it will sit (a click on the ruler opens the same box at that point); double-click a label to rename it; drag it to move it, and a region moves whole, keeping its length; right-click to delete it. The app asks for text in the page and never with `window.prompt`, which a macOS webview answers with `null` (`noWindowPrompt.test.ts` guards it). Each gesture goes through the session's line (`useSession`'s `edit`) as `add_marker`, `update_marker` or `remove_marker`: one node each, and a gesture that changes nothing (a label dragged back to where it was) appends none. Labels, and the transcript's words, stay with the audio across the tools that shift time: `time_edit::apply` (`crates/tools/src/tool/time_edit.rs`, ADR 0004) is called by `cut_range`, `insert_silence`, `paste_region`, `paulstretch`, `trim`, `change_speed`, `time_stretch` (with a ramp or a range, `ramp.rs`), `truncate_silence`, `cut_words`, `remove_fillers` and `edit_at_markers` (`labels_follow_edits.rs`); `repeat_selection` appends at the end and moves nothing. Labels move with every such edit; the words move only when the audio they were made from did (`words_follow` in `time_edit.rs`, #925): a transcript of a track follows an edit of that track, or any edit when sync-lock carries it to every track, a transcript of a file never moves, and one with no recorded source (an older project) follows every edit that remaps a transcript. `time_shift`, `move_clip` and `align_end_to_end` move a track's words through `TimeEdit::Shift` (#899); `align_to_beat` leaves them where they were. `export_labels` writes them as Audacity label text, or with `format` as chapters (Podlove Simple Chapters JSON or a CUE sheet), and `import_labels` reads the Audacity text back. The agent reaches the same edits through `find_markers` (read-only, paged, with the ids), `add_markers` (a list, or one every N seconds), `edit_markers` and `delete_markers` (by id or by a name and time filter) (#766): each call is one node, and the rules for what a label may be and how an edit is read are `session::check_marker_time`, `check_region` and `AnnotationEdit`, the ones `add_marker` and `update_marker` call too.

### Save As

Save As (`save_project_as`, `project::copy_project`) copies the folder without its caches: the folders directly under `.audiograph/` named in `tools::preview_cache::CACHE_DIRS` (`previews/` and `auditions/`), the same list the read scope grants by name, so a new cache is left out of copies and readable by the webview by being added there (#576). A folder of the same name anywhere else, the user's own or one under `derived/`, is copied. The copy is a snapshot of the head when it starts (#571), made in two parts. The store's own state (`nodes/`, `head`, `trail.json`, `view.json` and `project.json`) is copied holding the store's lock, so no edit is half-way through and the copied head's node is beside it. The audio and the rest of the folder are then copied with no lock held, while a staged handle the copy keeps (it writes nothing) counts as in flight, so the orphan sweep, the reclaimer and compaction delete nothing until the copy is done; audio is named by its content and otherwise only added to. Before the window moves to the copy, the copy is checked for its head, the head's node, and every file the head plays from `derived/` and `clipboard/` that was there when the lock was let go, and a copy missing one is an error that names it.

The copy's node files are the original's, byte for byte, so their clips name the original's absolute paths, and Save As opens the copy straight away, while the original is still there. The copy reads its own audio all the same (#612): `session::relocate` takes a clip that names a file in another project's `.audiograph/derived/` or `clipboard/`, or in its `generated/`, as this project's file of the same name when this project has it. Those three folders name their files by a hash of the audio with its rate and channel count (`tools::provenance::audio_hash`, whichever writer wrote the file since #620; a mixed-down track by the blake3 of its WAV file, which holds the layout too), so a file of one name is the same audio. A project written before #620 still has edit outputs and generated tones and noise named by the blake3 of their samples alone, which does not say at what rate or in how many channels; nothing is renamed, and a replay counts that older name as a match for the file it writes and rebuilds under the recorded one. A read only ever points a clip at a file that is there: a file of another project's `derived/` that is gone (the copy's own taken by its history sweep, and the original deleted or out of reach) is rebuilt by `rederive` into this project's `derived/` under its name, never into the other project's folder, and found there from then on. The rule is applied wherever the store reads a node, and the store keeps what it works out about each folder for as long as it is open, so the sweeps, which keep what the store's nodes name, keep exactly what the copy plays. Before it, a copy's open swept its whole `derived/` as unnamed and left it playing from the original's folder, and deleting the original then cost it every edit a replay cannot redo. A folder copied by hand and a moved project are read the same way. A copy that a build without the rule already swept is put right when it is opened while the original is still there (`tools::repair`): the files its nodes name that the original has and it lacks are copied in under the same names, planned under the store's lock from the nodes the open lists once for the orphan sweep and for this (a project that is not a copy costs one pass over its clips and no file system call), and copied on a thread of their own, which holds a staged handle so that the sweeps and compaction wait until it is done. It copies the head's audio first, then what no replay can rebuild and the blobs and generated audio, and other history only while `derived/` stays within the history sweep's cap, so the sweep and the repair never undo each other; what it leaves, a replay rebuilds into the copy. It only adds files, never over one (a no-replace rename, or a hard link; on a volume with neither, every copy fails and is logged), keeps each source's modification time for the history sweep's oldest-first order, stops while the disk still has 1 GiB free or at the first copy refused as full, and removes the staging files a killed repair left in `clipboard/` and `generated/`. A file it cannot copy is logged and skipped, and the next open tries again. Every file of the user's keeps pointing where it is, a take loaded in place from inside the original's folder included: Save As copies it, but the copy's clips go on naming the original's, which is not named by its content and is not rebound while it exists. Node files are not rewritten, since a node's id is the hash of its state and the ids are the file names, the parents and the head; so a copied node reads with paths its id was not hashed from, and `revert_to` moves the head to the node it names (`Store::set_head`) instead of appending its state, which would be a duplicate under another id.

---

## 7. Audio Engine

### Architecture

```
SessionState
    │
    ▼
┌────────────────────────────────────────────────┐
│  graph.rs — DSP graph construction             │
│  · One node per clip                           │
│  · Gain nodes per track                        │
│  · Mixdown bus                                 │
└────────────────────┬───────────────────────────┘
                     │
          ┌──────────▼──────────────┐
          │  mixer.rs — apply gains  │
          └──────────┬──────────────┘
                     │
          ┌──────────▼──────────────────────────────┐
          │  render.rs — offline render pipeline     │
          │  · Decode sources (audio-decoder)        │
          │  · Resample to session rate (rubato)     │
          │  · Mix tracks                            │
          │  · Encode to WAV (hound)                 │
          └──────────┬──────────────────────────────┘
                     │
          ┌──────────▼──────────────┐
          │  encode.rs — WAV writer  │
          │  (hound, 32-bit float)   │
          └──────────────────────────┘
```

### Public API

```rust
// crates/audio-engine/src/lib.rs

pub fn render_state_to_wav(
    state: &SessionState,
    out: &Path,
    range: Option<TimeRange>,  // None = full session
) -> Result<RenderReport>

// crates/tools/src/render.rs: the call the app makes (ADR 0011)
pub const MAX_CONCURRENT_RENDERS: usize = 1;
pub fn render_to_wav(state: &SessionState, out: &Path, range: Option<TimeRange>)
    -> Result<RenderReport>      // takes a RenderPermit around render_state_to_wav

pub struct RenderReport {
    pub frames_written: u64,
    pub sample_rate:    u32,
    pub channels:       u16,
    pub peak_dbfs:      f32,
    pub warnings:       Vec<String>,  // what the render left out; empty when nothing was
}
```

There is no native playback path. All playback happens in the webview — WaveSurfer and `<audio>` elements streaming rendered files from the loopback media server (`commands/media.rs`), including the A/B crossfade — so the engine never opens an output device. The only native audio I/O in the workspace is `crates/recorder` (cpal): microphone capture, and, since [#203](https://github.com/laadtushar/edytlab/issues/203), one output stream that plays a single in-memory buffer while the microphone is recorded on the same process clock, which is how the recording latency is measured (test sweeps) and what a punch-in's monitor uses (`punch_record`: the mix as it is outside the region, the mix with the target track muted inside it, the take cut out at the measured or typed latency). It is not a player. A cpal output crate (`audio-io`) and a `play_state` entry point existed until [#388](https://github.com/laadtushar/edytlab/issues/388) removed them: nothing called them, and `play_state` pushed a whole mix into a ~250 ms ring buffer that dropped whatever did not fit.

### What the Render Processes

Every track and every clip, with per-clip volume automation, per-track effect chains, sends into buses with their own chains, and the master chain (`crates/audio-engine/src/render.rs`, `effect_chain.rs`). The effect-chain tools edit a track's chain, the master chain with `scope: "master"`, or a bus's chain with `scope: "bus"` and the bus's name (a bus effect is heard only when a track sends to it); `audition_effect` takes the same three targets and stores nothing. `tempo_map` is read by tools — `select_region`'s beat ranges, for one — not by the renderer.

**A stored effect the renderer cannot run does not fail the render** (#520, #531). Only five kinds stream in a chain: `gain`, `limiter`, `low_pass_filter`, `high_pass_filter` and `notch_filter` (`STREAMABLE` in `effect_chain.rs`), and `add_effect`, `set_effect_bypassed` (switching on) and `audition_effect` refuse any other. A project saved by an older build can still hold one, on a track, a bus or the master. `effect_chain::build` leaves such an entry out, as it does a bypassed one, and renders the rest; `skipped_effects` lists every switched-on entry it left out, in signal order (tracks, then buses, then master), each with its scope, its index in the **stored** chain, its kind and why (`NotYetStreamable` or `Unknown`), and `render_warnings` turns each into a sentence. Both read the stored chains, so neither needs a render. Where the list goes:

- `RenderReport.warnings` carries the sentences. The tools that render (`render_preview`, `render_final`, `mix_to_new_track`, `export_multiple`, `audition_effect`) add a `warnings` array and a `Warning: …` line in `summary` when there are any and nothing when there are none. A cached preview has no report, so a hit recomputes them from the node's chains.
- The window gets the same findings as data, not as sentences. `get_render_warnings(node)` returns `RenderWarning[]` (`{ scope, effect_index, kind, reason }`) for any node, `render_range` returns `warnings`, and `prepare_compare` returns `a_warnings` and `b_warnings`; `render_preview` still answers a bare path. The window words them (`lib/renderWarnings.ts`): a notice above the timeline for the node on screen (`useRenderWarnings` asks again whenever that node changes, since a head move emits no event), a note after Export Selection naming the file and what it was written without, and each side's list under the A/B bar. A node id hashes the state, so the answer for an id never changes.

### Fast Path

A whole-session render that reduces to one track playing one source untouched is written by copying the source file's bytes instead of decoding and mixing. The conditions (one unsoloed track with one clip covering the whole source from frame 0, unity gain and pan, no track effects or sends, no active master-chain effect, no volume envelope or stretch/pitch/beat-grid metadata, source rate equal to session rate, no render range) live in `single_track_unity` (`graph.rs`) and `is_unity_passthrough` (`render.rs`). Everything else goes through the mixer.

---

## 8. ML Pipeline

### ONNX Runtime Setup

```rust
// crates/ml-pipeline/src/lib.rs
// Uses ort 2.0.0-rc.13 (pinned with `=`) with load-dynamic feature, built for ONNX Runtime API level 23
// Execution providers: CoreML (macOS) → CUDA (if available) → CPU, behind ort's `coreml` and `cuda` features
// Model files: loaded from disk, cached by blake3 hash
```

The runtime is loaded dynamically from `ORT_DYLIB_PATH`, from the directory the installer puts it in, or from a `libonnxruntime` next to the binary. This avoids linking ONNX into the binary (reduces binary size; allows model updates without recompilation).

`ort` is built for ONNX Runtime API level 23 (its `api-23` feature, declared once in the root `Cargo.toml` together with the exact `=2.0.0-rc.13` pin), and it refuses a library older than its API level, so any runtime from 1.23 on loads (1.31.0 was tried). The level is 23 and not 24 because the runtime to ship is 1.23.2, the newest release with a macOS build for Intel Macs (1.24 and later are arm64 only), so raising the level would strand them. A unit test in `ml-pipeline/src/runtime.rs` fails if it is raised. The reasoning is in the [decision on #383](https://github.com/laadtushar/edytlab/issues/383#issuecomment-6106785529).

`ml_pipeline::runtime::ensure()` does the loading, and every code path that builds an `ort` session (`ModelRegistry::load`, `WhisperModel::load`, `DemucsModel::load`) calls it first. It looks at `ORT_DYLIB_PATH` (a relative path is resolved against the executable's directory only), then the library file name in the bundle directory, then next to the executable. The bundle directory is where the installer puts the library, and the app registers it once in its setup hook (`ml_pipeline::runtime::set_bundle_dir`, refused unless the path is absolute and refused a second time, so nothing running later can redirect the search): `Contents/Frameworks` on macOS, found from the executable at `Contents/MacOS` (an executable anywhere else, such as a `cargo run` build, has none), Tauri's resource directory on Linux (`<exe>/../lib/edytlab`, which is `/usr/lib/edytlab` for a deb and `<mount>/usr/lib/edytlab` for an AppImage, and the executable's own directory in a `target/` build, where it is not counted as a bundle), and none on Windows, because the DLL sits next to the exe, which is searched anyway. `runtime::bundle_dir_for` is that layout as a pure function over the executable path. There is no working-directory, bare-name or system search: a library found in the directory the app was started from could have been planted there (CWE-427), and a system copy may be the wrong version. A candidate that is not an absolute path is refused outright, because the file that was checked and the file the system loader then opens could be two different files. `ort` 2.0.0-rc.12 could not report a library it failed to load: building the error re-entered its own initialisation and the thread blocked forever (through `ort::init_from` too). rc.13 fixed that, and `ort::init_from` now returns an error, but `ort`'s own load on first use (`Session::builder`, `ort::api()`) still panics when it fails, which aborts a release build, and it hands a bare or relative path to the system loader to search. So `ensure()` opens the library itself by absolute path and makes the checks `ort` would (the `OrtGetApiBase` entry point, version 1.23 or newer, the C API version), and hands it to `ort::init_from` only once they pass. A missing library is `Error::MissingRuntime { searched }` and one that fails the checks is `Error::RuntimeLoad`, where a model load used to hang while the agent held the dispatcher, store and engine locks. On macOS a library that is found is not opened on a system older than the runtime's minimum: dyld reports a too-new minimum only lazily, as an addendum to a symbol error, so the check is ours and the answer is `Error::RuntimeUnsupported { needs, running }` (`kern.osproductversion` against `min_macos` in `apps/desktop/src-tauri/ml-runtime.json`, which `runtime.rs` includes at build time, so the pin has one home; a version that cannot be read does not refuse, and neither does `10.16`, the stand-in macOS answers a process that has `SYSTEM_VERSION_COMPAT=1` set, which no macOS ever had; dyld still decides). On Windows the library is opened with `LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32`, so its own imports (`msvcp140.dll`, `msvcp140_1.dll`, `vcruntime140*.dll`) come from its directory and `System32` and are not searched for in the working directory or on `PATH`. `runtime::info()` is `ensure()` with the answer kept: the file that loaded, the version the library reports and which of the three places it came from. The `ml_runtime_status` command returns it for the line in Settings ("ONNX Runtime: 1.23.2 (bundled)", "not installed in this build", or the reason it cannot be used), loading the library on the blocking pool if it has not been. The tools turn either into a tool error that still says the feature is not implemented.

**What the installers carry.** Every release installer since v0.7.0 (the first after v0.6.1) carries ONNX Runtime 1.23.2 (CPU), the version `ml-runtime.json` pins, with its `LICENSE` and `ThirdPartyNotices.txt`. Each release leg fetches it with `scripts/fetch-ml-runtime.sh`, which checks the archive and the unpacked library against the manifest's SHA-256s, and builds with its platform's overlay, `apps/desktop/src-tauri/tauri.ml-runtime.<linux|macos|windows>.conf.json`, passed with `--config`; the base `tauri.conf.json` names none of it, so a build that has not fetched anything still builds. Where each file goes:

| Installer | Library | Notices |
|---|---|---|
| `.app` / `.dmg` | `Contents/Frameworks/libonnxruntime.dylib` (`bundle.macOS.frameworks`, signed with the app in a signed build) | `Contents/Resources/licenses/onnxruntime/` |
| `.deb` / AppImage | `/usr/lib/edytlab/libonnxruntime.so` (`usr/lib/edytlab` inside the AppImage) | `/usr/lib/edytlab/licenses/onnxruntime/` |
| `.msi` / NSIS | `onnxruntime.dll` beside `edytlab-desktop.exe`, with `msvcp140.dll`, `msvcp140_1.dll`, `vcruntime140.dll` and `vcruntime140_1.dll` (14.40 or newer, copied from the build machine's Visual Studio by `scripts/installer-ml-runtime.py stage-vc-runtime`; the app links its own C runtime statically, so only the library needs them) | `licenses/onnxruntime/` and `licenses/vc-runtime/NOTICE.txt` in the install folder |

After the build and before any upload, `scripts/installer-ml-runtime.py check` opens each installer (`dpkg-deb -x`, `--appimage-extract`, the `.app` and its `.tar.gz`, the mounted `.dmg`, `msiexec /a`, `7z`) and fails unless every file the overlay adds is there byte for byte, the library has the manifest's `library_sha256` (a signed macOS build re-signs the dylib, so there its signature and team are checked instead), every Visual C++ runtime DLL the installed `onnxruntime.dll` imports sits beside it, and the app binary from that installer, run as `edytlab-desktop --ml-runtime-status` (which prints the `ml_runtime_status` answer as JSON and exits without a window), loads that file as 1.23.2 and calls it bundled. `crates/ml-pipeline/tests/runtime_installers.rs` holds the overlays to `runtime::bundle_dir_for`, and `crates/tools/tests/release_ml_runtime.rs` holds both release workflows to fetch, overlay and check before they upload.

`ml_pipeline::fetched_model_path` downloads, verifies and caches a pinned artifact (URL, size and SHA-256 per file): it streams to a `.part` file, resumes with `Range`, re-hashes the `.part` from disk before renaming it into place, refuses a truncated or wrong-hash file and fetches it again once, can be cancelled, and runs its HTTP request on its own thread so it is safe to call from async code. It holds an OS lock on `<root>/<id>.lock` for the length of a fetch, so a second edytlab process (or the CLI) on the same data directory waits instead of writing into the same `.part`, and the re-hash means a writer that ignores the lock still cannot get an unverified file given its final name. Only https URLs are accepted (plain http only for localhost), and at most five redirects are followed.

**The speech model download.** `crates/ml-pipeline/models.json` pins one model, `whisper-base`: three files of `onnx-community/whisper-base_timestamped` at commit `608c49e61301901684bc36cac8f74b95ff6b5a8e` (the encoder, the int8 merged decoder and `tokenizer.json`, 138,644,904 bytes in all, about 139 MB), each with its URL, size and SHA-256. Every file was downloaded and hashed on 2026-10-22 and `tests/model_manifest.rs` pins the table. `ml_pipeline::ModelDownloads` (`models.rs`) drives `ModelStore` for the Settings row: `status` (not downloaded, downloading with bytes received of the total, ready, or failed with a reason; ready means every file was read and hashed again), `start_download`, `cancel` and `remove`. A download runs on a `std::thread` of its own and holds no store, engine, dispatcher or agent lock; its progress reaches the window as the `ml-model-progress` event (at most one per 100 ms), a cancel keeps the `.part` file so the next start resumes it with a `Range` request, and `remove` deletes the files the manifest lists, their partial files and the folders that leaves empty, and nothing else. Models live in `<app local data>/models/<id>/` (`app_local_data_dir()`, not `app_data_dir()`: on Windows the latter is the roaming profile, and 139 MB would follow the user to every machine they log on to), and `ml_pipeline::models::cached(id)` is the read-only lookup the `transcribe` tool uses to find one (it never downloads; `set_models_dir` registers the folder at launch). Four commands expose it (`ml_model_status`, `download_ml_model`, `cancel_ml_model_download`, `remove_ml_model`, in `commands/ml.rs`) and the "Speech model" and "Speaker model" rows in Settings → Account (`SpeechModelRow.tsx`, `SpeakerModelRow.tsx`; both are `ModelRow.tsx` with their own words, and the one call of the download is in it) call them. The commands take the model id, so the second row needed no new command: `speaker-diarization` (#168, two files from two Hugging Face repositories, about 33 MB) is added to `OFFERED_ML_MODELS` in `commands/ml.rs`, the allow-list `download_ml_model` checks before it starts anything.

Only the user's click downloads. `download_ml_model` is the one caller of `start_download`; nothing downloads at launch, when Settings opens, or from a tool or the agent (the `transcribe` tool of #384 finds the model with `models::cached` and, when it is missing, says it is not downloaded, with a card that sends the user to this row; it never fetches it, because a download is the user's to start: it is 139 MB from a third party). `crates/ml-pipeline/tests/only_the_user_downloads.rs` reads every crate's and app's source and fails if anything but the desktop commands names the downloader, or if `start_download` is called outside `download_ml_model`, and `speechModelOnlyOnClick.test.ts` does the same for the frontend (both rows share the one call). The requests go to `huggingface.co` (redirected to Hugging Face's CDN), one per file and more on a retry or a resume (`Range`, `Accept-Encoding: identity`, and `User-Agent: edytlab/<version>`), and carry your IP address, the file requested and that edytlab is asking, and no audio; there is no telemetry (see the privacy page). The model is `openai/whisper-base`, Apache-2.0 (its code is MIT), exported by the onnx-community; it is fetched at run time, not redistributed. The `transcribe` tool reads the files (see "Whisper (Transcription)" below): the runtime is in the installers and the app finds it there (Settings says "ONNX Runtime: 1.23.2 (bundled)"; a build from source has none and says "not installed in this build"), and `separate_stems` (#385) reads the stem model the same way: `htdemucs` is in `OFFERED_ML_MODELS`, and the Stem model row in Settings → Account (the third `ModelRow`, after the speech and speaker rows) downloads it on the user's click, 171 MB in two files from the `Intel/demucs-openvino` repository, the same host and the same privacy facts; a developer can instead put the files in place with `DEMUCS_MODEL_PATH`. Without one the tool says the model is not on this computer, names the Stem model row, and the agent tells the user. `crates/ml-pipeline/tests/model_real_download.rs` (`#[ignore]`) downloads the real files, cancels part-way and resumes, for a person or the opt-in ML workflow to run.

### Whisper (Transcription)

```
Input: WAV (any sample rate)
    │
    ▼  resample to 16 kHz mono (rubato)
    │
    ▼  log-mel spectrogram (80 bins, 30-second window)
    │
    ▼  Whisper encoder + decoder (ONNX Whisper-base), 30 s windows
    │
    ▼  word-level timestamps via DTW alignment
    │
Output: Vec<WordTimestamp> stored in SessionState.transcript

Run by the `transcribe` tool (#384): `ml_whisper::transcribe_observed` runs
this diagram on the pinned export, off the store lock, with the user's model
(downloaded in Settings → Account, or a developer's `WHISPER_MODEL_PATH`).
```

`ml_whisper::transcribe(model, samples, rate, channels, language, cancel)` turns any audio into words with start and end times and a confidence. It runs on the CPU (CoreML and CUDA are not measured):

- `export.rs` checks the names, element types and shapes of both sessions when `WhisperModel::load(folder)` opens them, so a different export (another size, one without the `_timestamped` attention outputs) is an error that says what differs. Only `base` is accepted, because only its alignment heads are known.
- `cached.rs` runs the merged decoder behind the `DecoderStep` trait of `decode.rs`: `use_cache_branch` is false on the first step of a sequence and true after, the self-attention cache grows by a position a step, the cross-attention cache of the first step is kept, and the cross-attention of the eight alignment heads is collected per step for `timing.rs`. It talks to ONNX Runtime through a small `DecoderRun` trait (`ort_io.rs` is the only code that touches `ort` tensors), so the hand-over is tested in CI with a fake.
- `segments.rs` cuts a decoded window into segments at the timestamp tokens and places the words in them, as upstream's `transcribe` and `add_word_timestamps` do (#659). The window is decoded with timestamp tokens (`DecodeConfig::with_timestamps`, upstream's `ApplyTimestampRules`); its text is then run again as one sequence with `<|notimestamps|>` in the prompt for the cross-attention (`CachedDecoder::alignment_attention`, upstream's `find_alignment`). A word that ran on across a pause is cut back to twice the median word, and the end of the last segment with words is where the next window starts.
- `chunk.rs` cuts long audio into 30 s windows. A window starts the next where its last finished word ended; text the model did not close with a timestamp is heard again by the next window; a window the model closed moves on whole; the advance has no floor but one frame, as upstream's seek has none, and more than three advances of half a second or less in a row make the next a whole window (upstream has no such guard). A looped hallucination is cut back on its text, since the timestamps in it only go up.
- `resample.rs` brings any rate and channel count to 16 kHz mono with the exact length and no filter delay.
- `refine.rs` pulls word edges in to the sound inside them: the aligner lays words end to end, so silence belongs to the word after it, and the base model's segment timestamps run end to end too, so they do not know a short lead-in. Edges only move inward, and between words spoken without a pause the aligner's boundary (about 0.14 s early) stays.
- Windows the model calls empty are passed over by upstream's rule (`P(nospeech) > 0.6` and a mean token log-probability of at most -1), which `DecodeConfig` holds.

Measured by hand against the real model (`crates/ml-whisper/tests/transcribe_known_words.rs`, `#[ignore]`d because CI has neither the model nor the runtime): on twelve synthetic words 0 are wrong and every start is within 0.23 s (mean 0.17 s, early); on the first list of words, which was changed after the model heard it, 1 of 9 is wrong; the same words as 44.1 kHz stereo, or with 0.6 s pauses between them, are heard the same; 48.6 s of them in shuffled order, two windows, comes back with all 84 words and 96% to 99% at their time; silence and noise give no words. A 7.3 s clip runs at 4x to 9x realtime on a shared four-core machine (the model is about 1 s of decoder and encoder per window of this length, and ONNX Runtime is the cost, not the Rust around it). That is one synthetic voice: it says the path works, not how accurate Whisper base is on hard audio. On real read speech (two LibriSpeech dev-clean chapters of about 8 minutes, `scripts/word-timing-eval`, #659) the median start is 0.065 s from the Montreal Forced Aligner's word and nine in ten are within 0.16 to 0.19 s; 3.7% to 6.9% of the words are wrong (spelling variants of names and titles, and real mishearings), where the same audio decoded without timestamp tokens lost whole stretches of speech (up to a fifth of a chapter).

**The tool** (`crates/tools/src/tool/transcribe.rs`, #384):

- It takes `track` (read as it sits on the timeline, so word times are session seconds) or `path` (a file that is not in the session; its times are the file's), and an optional `language`. `SpeechToText` is the seam: `WhisperSpeech` is the real one, and CI runs the whole tool against a fake (`TranscribeTool::with`).
- It finds the model without fetching anything: the ONNX Runtime check first, then `WHISPER_MODEL_PATH` if set (and it does not fall back when that is wrong), else `models::cached`.
- It runs **off the store lock** (`runs_off_the_lock`). If the user edits meanwhile, the call is run again on the new head: the re-run finds the same audio in the **inference cache** (`ContentHash::combine` of `provenance::audio_hash` of the decoded input, the model's fingerprint, and the language with `TRANSCRIPT_FORMAT`) and costs a hash, and it is refused if the edit changed the clips of the transcribed track. A repeat request, or the same clip on another track, is a cache hit too.
- It reports `kind: "transcribe"` progress, one event per 30 s window (`index` of an estimated `total` that can grow, `file` the track or file name), closed by a `done` from a drop guard however the run ends. Cancel is read before every window and every decoder step; a cancelled run appends nothing and is not cached. The three `progress` spellings it uses are the `ALLOWED` list of `tests/off_lock_tools.rs`.
- It appends one node whose `state.transcript` has the words and a `source` (`Track { id }` or `File`, `session::TranscriptSource`), so an edit by words cuts that track: `cut_words` and `remove_fillers` default to it and refuse another, and the Transcript tab cuts only a track the transcript is of. No speech found appends nothing.
- The result is a bounded listing (6,000 bytes): `[text, start_sec, end_sec]` per word if they fit, else sentence-sized segments with `from_word`/`to_word`, and it never carries a local path. It goes to the model provider like any tool result.
- Four problems answer with a marker the window turns into a card (`[speech_model_not_downloaded]`, `[onnx_runtime_unavailable]`, `[speech_model_damaged]`, `[speech_model_path_invalid]`; `transcribe`'s `Tool::view` makes a `ToolView::ModelSetup` (`model: speech`) from the start of its own error; `diarize` and `separate_stems` answer the same four with `[speaker_…]` and `[stem_…]` markers and their own model's card, #1398, since the window is never sent a tool's error text), each saying what the user does and that the agent does nothing itself.

Measured through the tool on the real model (release build, a shared four-core machine; `transcribe_end_to_end.rs`): the twelve known words with 0 wrong and every start within 0.22 s; 7 s of audio in 2.1 to 3.3 s the first time, which includes loading the model, and 3 to 6 ms the second, from the cache; `models::cached` takes 0.7 to 0.9 s to hash the 139 MB and then remembers a verified model by each file's size and modified time, so a repeat call is free; a Cancel lands in 0.4 to 1.3 s. That is one synthetic voice: it says the path works, not how accurate Whisper base is on hard audio.

Tested without a model in CI (`transcribe_tool.rs`, `transcribe_off_lock.rs`, `transcribe_progress.rs`, `transcribe_then_edit.rs`, and the `ai` and frontend tests), and on the real model by `crates/tools/tests/transcribe_end_to_end.rs` (`#[ignore]`d).

### Demucs (Stem Separation)

```
Input: a decoded file (any sample rate, mono, stereo or more)
    │
    ▼  first two channels, stereo; resample to 44100 Hz (RateConverter, in pieces)
    │
    ▼  mean and deviation of the whole mix, once
    │
    ▼  per 7.8 s segment (a new one every 5.85 s; the last one centred in its window):
    │     STFT (outside the graph)  ──► standardise x and xt (outside the graph)
    │     htdemucs ONNX graph (Intel's export, 2 inputs, 2 outputs)
    │     destandardise ──► iSTFT of x_out + xt_out, per source
    │     triangle-weighted overlap-add
    │
    ▼  what no later segment can change leaves at once (streamed, never the whole track)
    │
    ▼  undo the track normalisation; resample back to the file's rate; mono if it was mono
    │
Output: 4 stems (vocals / drums / bass / other), 16-bit WAVs of the file's own length
        in stem-cache/<hex>/, written beside the name and renamed when all four are whole
        (the agent then calls `load` on a stem, which copies it into the project)
```

`separate_stems` (#385) runs it: `track` (as it sits on the timeline) or
`path`, the pinned `htdemucs` model found with `ml_pipeline::models::cached`
(or `DEMUCS_MODEL_PATH`, a folder) and never downloaded by the tool,
progress per segment, Cancel before every segment, and a cache keyed on the
audio's `provenance::audio_hash`, the model and `STEMS_FORMAT`, kept under
1 GiB. It appends no node: `load` is the node, and `load` copies a stem out
of the cache into `derived/`, so the cache can be pruned or deleted at will.
It runs off the store lock and is held for approval (it writes hundreds of
megabytes). The graph is `HTDemucs.forward` with the STFT, the iSTFT and
the per-segment standardisation cut out; `crates/ml-demucs/src/htdemucs.rs`
does all three, from `htdemucs.py` and the reference pipeline for the export.
It is not a port of everything upstream does: `shifts` is 0, so the same audio
always gives the same stems and the cache cannot lie. Measured on a 4 vCPU
runner, release build: 1.6 to 1.7x realtime, 3.0 GB at the peak for a 5-minute
track with the CPU memory arena and memory pattern off (5.0 GB with ONNX
Runtime's defaults, which are 2.2x),
and on a mix of four known stems 16.1, 19.7, 13.7 and 10.4 dB SDR for vocals,
drums, bass and other. Settings' Stem model row downloads it (since v0.9.4); until
it is downloaded, a release build says "not on this computer".

Model variants available (`SUPPORTED_MODEL_IDS`):
- `htdemucs` (default)

`htdemucs_ft` is **not** supported: it is a bag of four fine-tuned
models, one per stem (four times the download and four times the
inference), and there is no pinned ONNX export of it ([#385](https://github.com/laadtushar/edytlab/issues/385)).
So there is no out-of-memory fallback to a smaller model either.
`htdemucs_6s`, with guitar and piano stems, is **not** supported
either: the tool rejects any id outside the list above. This section
used to list it (#233).

---

## 9. Memory and Skills

### Memory System

Two scopes, both stored as plain Markdown:

| Scope | Path | Edited via |
|-------|------|-----------|
| Global | `~/.edytlab/memory.md` | `read_memory` / `write_memory` commands |
| Project | `<project>/.edytlab/EDYTLAB.md` | same commands with `scope = "project"` |

Memory fragments are injected into the system prompt on every turn:

```xml
<edytlab-memory scope="global">
…global notes…
</edytlab-memory>
<edytlab-memory scope="project">
…project-specific notes…
</edytlab-memory>
```

The agent sees memory on every turn but has no tool to write it: none of the 115 registered tools touches memory. You edit it in Settings → Memory (the `read_memory` / `write_memory` commands), which is how BPM, speaker names or style preferences carry across turns and sessions.

### Skills System

Skills extend the agent's capabilities without modifying core code. They are Markdown files with YAML frontmatter stored under `~/.edytlab/skills/`.

```yaml
---
description: "Compress and EQ for podcast voice"
trigger: keywords
keywords: [podcast, voice, spoken word, interview]
enabled: true
---

When working on spoken-word content, apply gentle compression
(ratio 3:1, attack 10ms, release 80ms) before EQ...
```

Trigger types:
- `always` — injected into every turn
- `keywords` — injected when any keyword appears in the user's message
- `regex` — injected when the pattern matches the user's message

Matching skills are appended to the system prompt before the turn executes.

The skills in `apps/desktop/src-tauri/resources/skills/` ship inside the app, and `install_bundled_skills` keeps them current in the user's folder at every launch without touching what the user changed (`bundled_skills.rs`, #574). `~/.edytlab/skills/.bundled.json` records the hash of the text it installed for each file. A file whose hash still matches is replaced when the bundled text changes; an edited one is left alone, with the new text written beside it as `<name>.bundled.md` (the loader skips that name); a deleted one is not brought back. An install from before the record counts a file as unedited only if its text is a version that shipped before the record existed, listed in `pre_manifest_skills.json`. That list is frozen: it describes installs with no manifest and nothing else, so adding to it would make such an install take a skill added later for one the user deleted. A new or changed bundled skill needs no entry; `the_pre_manifest_list_never_changes` holds the list to that.

---

## 10. Agent Profiles and MCP Servers

### Agent Profiles

Override model, tool whitelist, and system-prompt addendum per session. Stored under `~/.edytlab/agents/`.

```yaml
---
description: "Podcast production — fast, focused"
model.provider: anthropic
model.id: claude-haiku-5-5
tools: [load, cut_range, normalize, trim, transcribe, render_final]
---

Focus on efficient spoken-word editing. Keep operations minimal.
```

Active profile is selected from Settings and persisted as a `.active` sidecar file in the profiles directory (`Workspace::set_active_agent_profile`).

### MCP Servers (Phase 5)

edytlab supports the Model Context Protocol for extending the agent with external tools. Configured in `~/.edytlab/mcp.json`.

```json
{
  "servers": {
    "my-server": {
      "command": "/usr/local/bin/my-mcp-server",
      "args": ["--config", "/path/to/config.json"],
      "env": { "MY_SECRET": "<keychain:my_secret>" },
      "enabled": true
    }
  }
}
```

Transport types: `stdio` (JSON-RPC over stdin/stdout; `command`/`args`/`env`, as above) and `sse` (HTTP Server-Sent Events; `url` and `headers` instead). The transport is inferred from which fields are present (`McpServerConfig` in `crates/mcp/src/config.rs` is untagged). A `<keychain:slot>` value in `env` is replaced with that secret when the server launches. The secret is an item you make yourself in the operating system's credential store, with the account `<slot>_api_key` under the service `app.edytlab.desktop` (for `<keychain:my_secret>`, the account `my_secret_api_key`). edytlab reads it when the server starts; it is not part of the single `secrets` item that holds the provider keys and the ChatGPT sign-in, and edytlab never writes or deletes it. A slot named after a model provider (`<keychain:anthropic>`, in any case) is never read for a server: that server is not started, and its error says why.

The MCP layer starts registered servers at app launch, discovers available tools via `tools/list`, and injects them into the agent's tool list alongside built-in tools. On Ollama the slim selection applies to them like any built-in tool (see [Request size](#request-size-and-small-context-models)): an MCP tool is sent in full when a message names it and otherwise only listed by name, after the built-in tools, and a long MCP tool list ends the names line with "and N more" (the built-in tools are never what it leaves out).

---

### The MCP server (`edytlab-mcp`)

The other direction of MCP: `crates/mcp-server` serves the tool registry to an outside agent (Claude Code, Claude Desktop, Cursor) over stdio. It is a library plus the `edytlab-mcp` binary, depends on `tools`, `session`, `audio-engine` and `skills` and not on `ai`, `mcp`, an HTTP stack or the keychain (`tests/dependency_tree.rs`), and makes no outbound request. The desktop does not depend on it. Design record: [ADR 0010](./adr/0010-mcp-server-mode.md); working rules: `docs/agents/mcp-server.md`.

- **One project, stdio.** `--project <dir>` is required; the process serves that folder and nothing else. Every call goes through `tools::Shared::dispatch` with the default registry, so the dispatcher's admission, locking and off-lock rules apply unchanged.
- **Tiers.** `--mode read|edit|full` picks the tools served, from lists pinned by name in `crates/tools/src/tiers.rs` (a tool is in no tier until classified). `read` is the non-mutating tools over a read-only store; `edit` (the default) adds the tools that append a node and write only inside the project; `full` adds file exports and the two history rewrites. `batch_apply`, `apply_recipe` and `transcribe` are in no tier.
- **Paths.** One resolver (`tools::confine`, shared with the planned web server) canonicalises every path argument: reads must land in the project or an `--import-dir`, writes in `<project>/exports/` or an `--export-dir`, never in the audio store's folders.
- **One writer across processes.** `edit` and `full` hold an exclusive advisory lock on the folder, taken in `session::live` and named by the folder's identity, in the per-user local data folder. The window takes the same lock, so the window and a writing server exclude each other; `read` takes none and sees the window's last saved head.
- **Progress and cancel.** Long tools report as `notifications/progress`, and `notifications/cancelled` stops one at its next checkpoint without appending a node.
- **Resources and prompts.** The project's tracks, buses, markers and history are read-only resources, and the enabled skills in `~/.edytlab/skills/` are prompts.

---

## 11. IPC and Event System

### Commands (Request/Response)

All Tauri commands are invoked through the frontend's `Transport` (`transport.invoke`, which wraps `@tauri-apps/api/core:invoke`; `src/lib/transport`). They are synchronous from the frontend's perspective (returns a Promise).

```typescript
// invoke("command_name", { arg1, arg2 })
const head = await invoke<NodeId>("get_session_head");
```

Errors propagate as Promise rejections. The `tauri-bridge.ts` layer wraps these into typed async functions.

### Events

The agent turn emits events via Tauri's event system (names in `crates/app-core/src/events.rs`). The core sends every event, and asks for every read grant, through the `Host` trait (`crates/app-core/src/host.rs`, ADR 0013 §3); the desktop's `TauriHost` (`apps/desktop/src-tauri/src/host.rs`) turns them into `AppHandle::emit` and the app's read scope (`host::read_scope`), so a hosted server can answer the same calls. The frontend subscribes with `listen()`, wrapped by `tauri-bridge.ts` over `transport.listen`. These are Tauri events, not SSE — SSE is only the wire format between `crates/ai` and the LLM provider.

| Event name | Payload | When emitted |
|-----------|---------|-------------|
| `agent://text-delta` | `{ text: string }` | Each text chunk streamed from the LLM |
| `agent://tool-call` | `{ name: string, id: string }` | Tool execution starts |
| `agent://tool-call-end` | `{ id: string, ok: boolean, not_run: boolean, view?: ToolView }` | Tool execution completes, or the call was announced and will never run (`ok: false`, `not_run: true`: declined, reworded, unanswered, over the tool budget, or in a step the model refused). `view` is a result's chart or player, or, for a failed `transcribe`, `diarize` or `separate_stems` whose problem the user fixes, `{ type: "model_setup", model, problem }` (`model`: `speech`, `speaker`, `stem`; `problem`: `model_not_downloaded`, `runtime_unavailable`, `model_damaged`, `model_path_invalid`): the window is never sent a tool's error text, so the loop makes this from the marker the tool's error begins with (`MARKERS` in each of the three tools, read back by that tool's own `Tool::view`; the loop asks the tool that ran, so no other tool's result or error can draw a view, #1388) and the window draws a card from it |
| `agent://node-created` | `{ node_id: string }` | An agent tool call moved the session's head, to a new node or one already there (`revert_to`); `node_id` is the store's head after the call. Not sent for a call that left the head where it was (`name_node`, a read) |
| `agent://done` | `{}` | Turn complete (no more tool calls) |
| `agent://plan` | `{ steps: object[] }` | A plan, or the held first edit, awaits approval; the turn is suspended (see [Plan first](#plan-first)) |
| `agent://plan-rejected` | none | The user declined the plan or the held edit; the turn ended with no `done` |
| `agent://plan-unavailable` | `{ reason: string, first_edit_held: boolean }` | A plan was asked for and none arrived; `first_edit_held` says whether the first edit will be held for approval or the turn proceeds with no gate |
| `tool-progress` | `ToolProgress` | Progress from a long-running tool (and `select_region`'s match) |
| `marker-changed` | none | Marker/annotation added, renamed, moved or removed |
| `chatgpt://status` | the ChatGPT sign-in status (no token, no path) | The sign-in changed: begun, ended, cancelled, signed out, session ended, message kept or taken (see "ChatGPT in the desktop") |
| `ml-model-progress` | the model's status | A speech-model download starts, progresses (at most one per 100 ms), ends or is removed |
| `menu://open-file` | none | The native menu's File > Open Audio… was chosen |

### Lock Ordering (Deadlock Prevention)

`Workspace` holds the store (`Arc<Mutex<Option<LiveStore>>>`) and the dispatcher behind separate locks. Renders are limited by a named permit (`tools::render::RenderPermit`, `MAX_CONCURRENT_RENDERS` = 1, [ADR 0011](./adr/0011-render-permit.md)), not by a lock in `Workspace`: it is taken for the renderer call only, so a render never holds it while it waits for the store. The invariant:

```rust
// CORRECT — drop the store lock before the render takes its permit
let state = {
    let store = lock_std(&app_state.store, "store")?;
    store.get(id)?
};
// store lock dropped here
tools::render::render_to_wav(&state.state, ...)?; // takes and releases a permit

// WRONG — holding the store while a render waits for its permit
let store = lock_std(&app_state.store, "store")?;
tools::render::render_to_wav(&store.get(id)?.state, ...)?;  // every command waits for the render
```

The agent's tool dispatch (`tools::Shared::dispatch`) follows the same order:

1. The dispatcher lock is taken alone, to admit the call and clone the tool, and released before any other lock is taken. (The agent used to take dispatcher then store, while `run_track_tool` and `batch_load` take store, then dispatcher: two orders, a deadlock waiting for the right timing.) This is a rule about the agent's dispatch, not about the dispatcher everywhere: `refresh_dispatcher_for_server` holds the dispatcher while it takes the MCP registry's lock, and dispatcher then registry is the order in use, so the reverse must not be added.
2. A tool that runs off the lock (see [Off-lock tools](#off-lock-tools)) takes only the store lock, twice and briefly: to stage a handle, and to commit it. Nothing is locked while it runs.
3. Any other tool takes store, then clipboard, and keeps them for the call. A render in it takes a permit for the renderer call only.

The registry of live stores (`session::live::Registry`, [#534](https://github.com/laadtushar/edytlab/pull/534), moved into `session` by #566) is a leaf: its lock is taken alone, to look a folder up or register a store, and none of the store, dispatcher, agent or `Workspace` locks is taken while it is held, and no store is dropped under it (a folder's identity is worked out, and a store built, outside it). It may itself be taken while a store lock is held (a tool that opens folders of its own, `batch_apply`, does), which is safe because it waits for nothing. In `open_project_with` (`open_project.rs`, where the order is also written) the order is registry (alone), then the store's lock (held across the re-read, the sweep and the swap), then, with the store lock dropped, `open_project::set_open_project`, which takes the store slot's lock and then the project directory's. The one other path that takes several of these is `release_replaced_project` (a project folder replaced at the same path, #566): the agent's lock (`try_lock_owned`, never waited for), then the registry (`Store::replaced_holder`, alone), then the old store's lock (`try_lock`, never waited for, and held until the window has let go, so no command can stage an edit between the check and the release), then the `store` slot, then `project_dir` (`Workspace::release_open_project_if_exclusive`), and last, with every one of those let go, the window-mix hold is released (`Workspace::release_window_mix`, as `open_project::set_open_project` does), because that lock is taken alone (#607). It is the only path that holds a store's lock across the window's slots. It reverses nothing: the agent's lock is taken before the slot everywhere (`rebuild_agent_into` does too, and a turn holds it across the whole turn), and no path takes a store's lock while holding the slot (`store_handle()` drops the slot before its caller locks the store).

The preview cache's holds (`HELD` in `crates/tools/src/preview_cache.rs`, #575) are behind a lock that is the last one taken: a render takes it after its staging file is renamed into place, with whatever the caller holds (a tool holds the store lock), and keeps it only while it evicts, which lists the cache folder and removes files. Dropping the last hold on an entry takes it too, and evicts under it. The open compare's slot (`Workspace::compare`) drops holds while it is locked, so it is locked with nothing else held: `prepare_compare` takes it alone to begin a compare (after holding the new pair, so ending the old one cannot evict a side the two share) and again, after both sides are rendered, to keep their holds, and `end_compare` takes nothing else. The window's mix slot (`Workspace::window_mix`) is locked the same way: `render_preview` holds the entry before it looks it up, takes the slot alone once the render has succeeded, and drops the hold it replaced after the slot is unlocked; `open_project::set_open_project` takes it alone after the store and project slots are released.

A command that reads the session while an off-lock tool runs gets the head as it was when the tool started. The tool's node appears when it commits, and `agent://node-created` is emitted after that, so a refresh triggered by the event sees it.

Save As (`project::copy_project`) takes the store lock alone, to copy the history and stage the handle that keeps the sweeps off its copy, and lets go of it before the audio is copied. It takes no other lock; opening the copy afterwards follows `open_project_with`'s order.

---

## 12. Security Model

### API Key Storage

- Keys are stored in the **OS-native keychain** (macOS Keychain, Windows Credential Manager, the Secret Service on Linux; with none running, the kernel keyring for the current boot only — see [Keychain Integration](#keychain-integration))
- edytlab never transmits keys to its own servers
- Keys are read at runtime, signed into HTTP requests in-process, and sent directly to provider endpoints
- Keys are never logged or written to disk outside the OS keychain

### Audio Privacy

- Audio processing runs 100% in-process
- ONNX models run locally. Whisper does (`transcribe`, #384) and so does Demucs (`separate_stems`, #385). Audio bytes never leave the machine. What the speech model hears does reach the model provider as text: the words `transcribe` returns are a tool result, and tool results are part of the chat request (a bounded listing, `RESULT_BUDGET_BYTES`, never the audio)
- Network traffic is LLM API calls (text tokens only), the requests of the plugin URLs and MCP servers you configure, and, from 0.8.0, the speech model download you start by clicking Download in Settings (the files come from `huggingface.co`; see "The speech model download" above), and, only if you sign in with ChatGPT, requests to `auth.openai.com` (the sign-in and token renewal) and `api.openai.com` (the model calls and the model list), and, only if you turn on Send crash reports (off by default), scrubbed error reports to Sentry (see "Crash Reports" below)

### Crash Reports (opt-in)

`crates/app-core/src/crash_reports.rs` (#958). Reporting is **off by default** and
inert unless three things hold: the build was given a DSN at build time
(`option_env!("EDYTLAB_SENTRY_DSN")`, which `release-dev.yml` and
`release-signed.yml` pass from a repository variable or secret; none is
committed, and a build from source or CI has none), the person turned on Send
crash reports in Settings → Account (`crash_reports` in
`~/.edytlab/settings.json`, beside Plan first, never the keychain), and the
event has been through `scrub_event`, the client's `before_send`. Until the
switch is on no `sentry::Client` exists, so there is no transport, no thread
and no request; turning it off closes the client, turning it on makes a new
one, and neither needs a restart. The client is built by hand (no
`sentry::init`: nothing reads `SENTRY_*` from the environment, no default
integration installs a hook) and sends through `HttpTransport`, the
`reqwest` 0.12 + rustls the app already uses. Panics are reported from a hook
installed once at startup in a build with a DSN (release builds unwind, #908);
the webview's uncaught errors come through `report_webview_error`
(`lib/crashReports.ts` forwards `error` and `unhandledrejection`, each distinct
error once, at most 20 a launch), so there is one client and one consent check
and the CSP is unchanged. No tracing, sessions, logs, metrics, breadcrumbs or
replay; `send_default_pii` is false. The scrubber removes the user, request,
host name, breadcrumbs, `extra`, modules, debug images, frame variables and
source lines, and in every other string the home folder, each project folder
opened in the launch and the app's own folders (replaced by `~`,
`<project>`, `<app config>`, `<app data>`), anything quoted, keys and tokens,
email addresses and, in messages, every other absolute path. Its rules are
pinned by the module's tests, which also run the real transport against a
local listener to show that nothing connects while the switch is off.

### Tauri Permissions

Tauri's security model requires explicit capability declarations. `apps/desktop/src-tauri/capabilities/default.json` grants only `core:default` and the dialog plugin (`dialog:default`, `dialog:allow-open`) for the file pickers. There is no filesystem plugin: reading source audio and writing renders happen in Rust commands.

The window reads files only through the loopback media server (`commands/media.rs`), which serves what the app's read scope allows (#1370; the asset protocol is not compiled in). The scope (`host::read_scope`, Tauri's own file scope made from code) starts at `$APPDATA/**`; the app adds each project's folder as it opens (`allow_assets_in_dir` in `commands/project.rs`), with its `previews/` and `auditions/` caches by name, which is where both a preview and each side of an A/B compare live, and each individual file it hands the timeline (`list_tracks` grants each lane's file through `Host::grant_read_file`), rather than everything the user can read.

macOS hardened runtime entitlement allows outbound HTTPS to LLM provider endpoints.

### Content Security Policy

The WebView is CSP-restricted. The Tauri shell never fetches arbitrary URLs from the renderer process. All network calls go through Rust (`reqwest`).

---

## 13. Data Flow: Single User Turn

Full end-to-end trace from user input to UI update:

```
[User] types message in Chat
    │
    ▼ React → tauri-bridge.sendMessage(text)
    │
    ▼ invoke("send_message", { text, disabledTools }) → Rust commands/agent.rs
    │
    ▼ acquire Agent lock → agent.turn(text, on_event)
    │
    ▼ Build system prompt:
    │   base instructions
    │   + memory.render()  (global + project markdown)
    │   + matching skill bodies
    │   + profile body (if active)
    │
    ▼ Serialize with the wire codec (`StreamCodec::serialize_request`)
    │
    ▼ HTTP POST → provider endpoint (SSE)
    │
    ┌─────────────────────────────────────────────────┐
    │  FOR EACH SSE CHUNK:                            │
    │    codec.parse_stream_chunk() → StreamEvents   │
    │    TextDelta → emit agent://text-delta          │
    │    ToolUseStart → emit agent://tool-call        │
    │                → dispatch to ToolDispatcher     │
    │                → tool mutates Store            │
    │                → Store appends new NodeId       │
    │                → emit agent://node-created      │
    │                  (if the store's head moved)    │
    │                → emit agent://tool-call-end     │
    │    If more tool_calls → loop back               │
    └─────────────────────────────────────────────────┘
    │
    ▼ emit agent://done → React updates UI
    │
    ▼ [User] sees text streamed into Chat,
         tool badges in MessageBubble,
         waveform updates on Timeline,
         new node in GraphView
```

---

## 14. Extension Points

### Adding a New LLM Provider

1. Add a struct implementing `LlmProvider` in `crates/ai/src/provider.rs`
2. Add it to `SUPPORTED_PROVIDER_IDS` and the `provider_from_id()` factory
3. Say which wire format it speaks (`wire_format()`). Request serialization and stream parsing belong to that format's codec in `crates/ai/src/wire.rs` (ADR 0007), not to the provider: an OpenAI-compatible API is `ChatCompletions` and needs nothing more, as Groq, Gemini and Ollama do; a new format is a new `WireCodec`
4. Give it an arm in `list_models_for_at()` in `crates/ai/src/models.rs`, or picking it shows "unsupported provider id" where the model list belongs
5. Update the `ProviderId` TypeScript union in `tauri-bridge.ts` and the `PROVIDERS` list in `components/Settings.tsx`

No per-provider keychain code is needed: the slots are keyed by provider id (`<id>_api_key` in the `secrets` item; `<id>_model`, `<id>_base_url` in the settings file), and the provider commands (`commands/settings.rs`, through `agent_settings.rs`) check ids against `SUPPORTED_PROVIDER_IDS`. A keyless provider overrides `requires_api_key()`. A provider whose models usually run with a small context window (a local one) overrides `tool_set()` to `ToolSet::Slim`; every hosted provider keeps the default, `Full`, and Anthropic must, for its prompt cache (see [Request size and small-context models](#request-size-and-small-context-models)).

### Adding a New Tool

1. Create `crates/tools/src/tool/<name>.rs` implementing the `Tool` trait, and export it from `crates/tools/src/tool/mod.rs`
2. Return the tool descriptor, including the JSON schema for the input, from `schema()`
3. Register it in `ToolDispatcher::default_dispatcher()` in `crates/tools/src/dispatcher.rs`
4. Tests: cover happy path, invalid input, edge cases (empty session, out-of-range times)
5. Regenerate [tools-reference.md](./tools-reference.md) (`UPDATE_TOOLS_REFERENCE=1 cargo test -p tools --test tools_reference_doc`) and add the tool to `website/lib/docs/tools-data.ts` — both are checked by tests
6. Nothing to do for local models: Ollama is sent a core of common tools plus the ones a message names, so a new tool reaches it by being named, and is listed by name in the system prompt until then (a test checks that every permitted tool is sent or listed). If it is an edit a small model should see without being asked, add it to `SLIM_CORE_TOOLS` in `crates/ai/src/tool_selection.rs`; a test holds the core's compacted size within its budget. If people will ask for it in words that are not in its name ("less harsh" for `de_esser`), add a `Cue` there; the three phrasings in `request_size.rs` show how

### Adding a Skill

Drop a `.md` file with YAML frontmatter into `~/.edytlab/skills/`. No recompile needed.

To change a skill that ships with the app, edit it under `apps/desktop/src-tauri/resources/skills/`; nothing else needs updating. Users who have not edited the old copy get the new one at their next launch. Do not add the new text to `crates/app-core/src/pre_manifest_skills.json` (see above); `node scripts/pre-manifest-skill-hashes.mjs --check` verifies that file against the git history (full history needed: `git fetch --unshallow` in a shallow clone).

### Adding an Agent Profile

Drop a `.md` file with YAML frontmatter into `~/.edytlab/agents/`. No recompile needed.

### Adding an MCP Server

Edit `~/.edytlab/mcp.json` via Settings → MCP, or directly. Tools from the server become available to the agent on next restart.

---

*Kept current by the staleness sweep in `CLAUDE.md`; it describes `main`, not a release.*
