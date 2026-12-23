---
title: "Development guide"
description: "Dev setup for macOS, Windows and Linux, daily workflow, testing, debugging, building a release, CI and common issues."
---

> Complete guide to setting up, building, testing, and debugging edytlab. Covers every platform.

---

## Table of Contents

1. [Prerequisites](#1-prerequisites)
2. [Initial Setup](#2-initial-setup)
3. [Development Workflow](#3-development-workflow)
4. [Project Structure Deep Dive](#4-project-structure-deep-dive)
5. [Running Tests](#5-running-tests)
6. [Debugging](#6-debugging)
7. [Building for Release](#7-building-for-release)
8. [CI Pipeline](#8-ci-pipeline)
9. [Environment Variables](#9-environment-variables)
10. [Common Issues and Fixes](#10-common-issues-and-fixes)
11. [Acceptance Gate](#11-acceptance-gate)

---

## 1. Prerequisites

### All Platforms

| Tool | Version | Install |
|------|---------|---------|
| Rust | 1.94 (auto via `rust-toolchain.toml`) | `curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs \| sh` |
| Node.js | 22.22.2+ (CI uses 24) | [nodejs.org](https://nodejs.org) or `nvm install 24` |
| pnpm | 10.34+ | `npm install -g pnpm` |
| Git | Any recent | |

### macOS

```bash
# Xcode Command Line Tools (required for linker, ar, etc.)
xcode-select --install

# Homebrew (recommended for dev tooling)
/bin/bash -c "$(curl -fsSL https://raw.githubusercontent.com/Homebrew/install/HEAD/install.sh)"
```

Minimum macOS version: **11.0 (Big Sur)**. The app targets Universal (arm64 + x86_64).

### Windows

1. **Visual C++ Build Tools**: Install via [Visual Studio Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/). Select "Desktop development with C++".
2. **WebView2**: Bundled with Windows 11 and updated Windows 10. The installer bootstraps it if absent.

> **Note:** On Windows, always use PowerShell (not Git Bash / WSL bash) for `git`, `pnpm`, and `cargo` commands. The Bash tool in Claude Code cannot resolve Windows paths reliably.

### Linux (Ubuntu 22.04+)

```bash
sudo apt-get update
sudo apt-get install -y \
  libgtk-3-dev \
  libwebkit2gtk-4.1-dev \
  libayatana-appindicator3-dev \
  librsvg2-dev \
  libssl-dev \
  libasound2-dev \
  libdbus-1-dev \
  pkg-config \
  patchelf
```

`libdbus-1-dev` and `pkg-config` are for the keychain: on Linux `crates/ai` reaches the Secret Service over D-Bus (#394). It is the list every Linux build in CI installs, through `scripts/ci/install-linux-build-deps.sh` — note `libayatana-appindicator3-dev`, not the older `libappindicator3-dev`. `patchelf` is only needed to bundle an AppImage; the release build also adds `libfuse2t64` (Ubuntu 24.04's name for `libfuse2`) for that.

### ML Model Files (Whisper/Demucs)

**Transcription and stem separation work once their models are on the machine.** What each needs:

- **Transcription** (`transcribe`, #384) runs the pinned Whisper export on
  the CPU. It needs two things on the machine, and the tool never fetches
  either:
  - **ONNX Runtime 1.23.2.** The release installers carry it; a build from
    source does not. Point `ORT_DYLIB_PATH` at a copy
    (`scripts/fetch-ml-runtime.sh <platform> <dir>` prints the path; see the
    table below). Without it the tool answers `[onnx_runtime_unavailable]`
    and the window shows a card that says so.
  - **The speech model**, about 139 MB. In the app the user presses
    **Download** in Settings → Account (from v0.8.0). From
    source you can do the same, or set `WHISPER_MODEL_PATH` to a folder of the
    three files (below), which takes precedence. Without either the tool
    answers `[speech_model_not_downloaded]` and the window's card sends the
    user to Settings → Account. A `WHISPER_MODEL_PATH` that is set to
    something that is not that folder answers `[speech_model_path_invalid]`
    (it does not fall back to the downloaded model: you asked for that
    folder). A downloaded model that will not load answers
    `[speech_model_damaged]` (Remove it in Settings and download it again).
  Nothing downloads except the click: not at launch, not when Settings
  opens, not from a tool or the agent (`ml-pipeline`'s
  `only_the_user_downloads.rs` fails if another path could). Transcribing
  sends no audio anywhere and makes no request; the words it finds reach
  your AI provider like any tool result, as a bounded listing.
- **Stem separation** (#385): `ml-demucs` runs HT-Demucs v4 on ONNX Runtime
  (`DemucsModel::separate_to_dir`, tested end to end on the real model in the
  `ml.yml` workflow), and the pinned model is `htdemucs` in `models.json` (two
  files, 170.7 MB, from `Intel/demucs-openvino`). The `separate_stems` tool runs
  it (`track` or `path`; four 16-bit WAVs in `<project>/.audiograph/stem-cache/`,
  progress per segment, Cancel, a cache kept under 1 GiB; it appends no node, so
  the agent calls `load` on a stem). It needs the same two things as
  `transcribe`, and never fetches either: **ONNX Runtime 1.23.2** (`ORT_DYLIB_PATH`
  in a build from source) and **the stem model**, about 171 MB, which the user downloads
  with the Stem model row in Settings → Account (a developer can set
  `DEMUCS_MODEL_PATH` to a folder of the two files instead). It needs about 4 GB of
  free memory and takes about half the audio's length on a 4-core CPU.
- `ml_pipeline::fetched_model_path` downloads, hash-checks and caches a
  pinned model artifact (tested against a local HTTP server). Three models are
  pinned: the speech model `whisper-base` (about 139 MB from
  huggingface.co, `crates/ml-pipeline/models.json`), the speaker model
  `speaker-diarization` (about 33 MB, two files, #168) and the stem model
  `htdemucs` (about 171 MB, two files, #385; the Stem model row), and
  the app downloads each model it offers **only when you click its Download** in Settings → Account (`Speech
  model`; from v0.8.0), with a progress bar, Cancel (a resume with a `Range` request
  carries on from what arrived) and Remove. The `transcribe` tool finds the
  files there with `ml_pipeline::models::cached`, which hashes them (0.7 to 0.9 s in a release
  build; later calls skip the hashing while each file's size and modified time
  are as they were when it verified them). To fetch the real files from a shell, as
  a check of the pins:
  `cargo test -p ml-pipeline --test model_real_download -- --ignored --nocapture`.
- If a model variable below names a model but there is no ONNX Runtime
  library, `separate_stems` returns a tool error that says so (telling the
  agent to leave it to the user), and `transcribe` returns the
  `[onnx_runtime_unavailable]` answer. They used to hang the agent.

[//]: # "historical:begin"

Earlier revisions of this guide described a `~/.edytlab/models` cache, an
automatic first-use download, a `scripts/fetch-models.sh` installer and
an `EDYTLAB_MODEL_DIR` override. None of those existed: the script was
never in the repository, the download path was never wired up, and
`EDYTLAB_MODEL_DIR` was read by no code in the tree. They are removed
rather than corrected, because the honest instruction at the time was "wait".

[//]: # "historical:end"

`WHISPER_MODEL_PATH` and `DEMUCS_MODEL_PATH` *are* read. `WHISPER_MODEL_PATH`
is how a developer points `transcribe` at a speech model that is not the one
the app downloaded; `DEMUCS_MODEL_PATH` points `separate_stems` at a
developer's model folder, tried before the model the user downloaded. `WHISPER_MODEL_PATH` names the speech model's
**folder**, the one that holds `onnx/encoder_model.onnx`,
`onnx/decoder_model_merged_int8.onnx` and `tokenizer.json` as
`crates/ml-pipeline/models.json` pins them (it used to name a single file);
`DEMUCS_MODEL_PATH` names the stem model's **folder** (it named a file until
#385), the one that holds `htdemucs_fwd.onnx` and `htdemucs_fwd.onnx.data` side
by side, because the graph refers to its weights by that name. The ignored
`ml-whisper` and `tools` tests read the same variable. `htdemucs` is the one Demucs
model id, and the default, so `DEMUCS_MODEL_PATH` is the one Demucs
variable. `htdemucs_ft` and its `DEMUCS_FT_MODEL_PATH` are gone: it is a
bag of four models with no pinned ONNX export ([#385](https://github.com/laadtushar/edytlab/issues/385)).

#### Running the model tests locally

These are the tests CI cannot run, because they need the real speech model
and the real ONNX Runtime. They are `#[ignore]`d, so a plain `cargo test`
lists them as ignored, and asking for them with `--ignored` makes them
**fail** (not skip) if what they need is missing:

```bash
# ONNX Runtime 1.23.2, checked against apps/desktop/src-tauri/ml-runtime.json
export ORT_DYLIB_PATH="$(scripts/fetch-ml-runtime.sh linux-x64 /tmp/ml/ort)"
# the folder of the three whisper-base files (about 139 MB), each checked
# against the size and SHA-256 in crates/ml-pipeline/models.json; run again,
# it downloads nothing, and a file that has been damaged is downloaded again
export WHISPER_MODEL_PATH="$(scripts/fetch-ml-model.sh whisper-base /tmp/ml/whisper-base)"

# the words, their start times and the realtime factor (--release is much faster)
cargo test -p ml-whisper --release --test transcribe_known_words -- --ignored --nocapture --test-threads=1
# the `transcribe` tool end to end: the known words through a session, the
# cache, cut_words and remove_fillers on the real transcript, language, the
# model found the way the app finds it, and Cancel
cargo test -p tools --release --test transcribe_end_to_end -- --ignored --nocapture
# the tool's answers for a model that is not there or will not load
cargo test -p tools --test transcribe_load_errors -- --ignored
# the two ignored tests in ml-whisper's smoke file, which load the model
cargo test -p ml-whisper --release --test transcribe_smoke -- --ignored --nocapture --test-threads=1
# the downloader against huggingface.co (writes to a temporary folder of its own)
cargo test -p ml-pipeline --release --test model_real_download -- --ignored --nocapture --test-threads=1

# the speaker model (32.5 MB, #168): its folder holds segmentation/ and embedding/
export DIARIZE_MODEL_PATH="$(scripts/fetch-ml-model.sh speaker-diarization /tmp/ml/speaker-diarization)"
# both networks on 40 s of the AMI corpus, against pyannote.audio's algorithm run on the same files
cargo test -p ml-diarize --release --test real_model -- --ignored --nocapture --test-threads=1
# the `diarize` tool end to end on the same excerpt: two speakers through a
# session, no node written, and the second request answered from the cache
cargo test -p tools --release --test diarize_end_to_end -- --ignored --nocapture

# the stem model (170.7 MB, #385): its folder holds htdemucs_fwd.onnx and htdemucs_fwd.onnx.data
export DEMUCS_MODEL_PATH="$(scripts/fetch-ml-model.sh htdemucs /tmp/ml/htdemucs)"
# the pipeline on the real runtime with a committed model that has the
# htdemucs graph's ports and none of its network (seconds, no model needed)
cargo test -p ml-demucs --release --test onnx_split -- --ignored --nocapture --test-threads=1
# the real model on a fixture mixed from known stems (tests/fixtures/stems/):
# each stem's SDR, the realtime factor, and five minutes of audio with the peak memory
cargo test -p ml-demucs --release --test real_model -- --ignored --nocapture --test-threads=1
```

`scripts/fetch-ml-model.sh` is for this and for CI: the app never runs it,
and nothing it ships downloads a model except the user's click on Download.
To run all of it on GitHub instead, dispatch the **ML** workflow
([Workflow: `ml.yml`](#workflow-mlyml-ml)).

The test audio, `crates/ml-whisper/tests/fixtures/speech_words.wav`, is
`espeak-ng` output (`make_speech.py` regenerates it, with the exact word
times in `speech_words.json`); see the header of
`tests/transcribe_known_words.rs` for what it does and does not show, and for
`speech_words_first_draft.wav`, the first list of words, which is measured
beside the one the test asserts on and not asserted on.

---

## 2. Initial Setup

```bash
# 1. Clone
git clone https://github.com/laadtushar/edytlab.git
cd edytlab

# 2. Install Node dependencies (all workspaces)
pnpm install

# 3. Verify the Rust toolchain is installed
# (rust-toolchain.toml is auto-applied by rustup)
rustup show

# 4. Build the Rust workspace to catch any compile errors early
cargo build --workspace

# 5. Start the desktop app in development mode
pnpm tauri:dev
```

The **first build takes 5–20 minutes** — Cargo compiles the full workspace plus Tauri dependencies. Subsequent builds are incremental and typically complete in under 30 seconds.

### Directory of the `pnpm tauri:dev` shortcut

`pnpm tauri:dev` is defined in the root `package.json` and expands to:
```bash
pnpm --filter @edytlab/desktop tauri dev
```

Which in turn runs the Tauri CLI (`@tauri-apps/cli`, the desktop package's `tauri` script) — `tauri dev`, which starts Vite and builds `apps/desktop/src-tauri/`.

### Setting up an API Key (or the ChatGPT plan) to use the agent

1. Get a key from any supported provider:
   - Anthropic: https://console.anthropic.com/settings/keys
   - OpenRouter: https://openrouter.ai/keys
   - OpenAI: https://platform.openai.com/api-keys
   - Groq: https://console.groq.com/keys
   - Google Gemini: https://aistudio.google.com/apikey
   - Ollama: no key — run a local Ollama daemon (`ollama serve`, then `ollama pull llama3.2`)

2. In the running app, click the gear icon → pick the provider → enter your key. The key is stored in your OS keychain (one item, `secrets`, for all keys) — never on disk or committed to git. The provider, model, base URL and reasoning effort are not secrets: they are in `provider-settings.json` in the app's config folder.

That is six API providers. The seventh way in is not a key: with a ChatGPT Plus or Pro plan, pick **ChatGPT plan** in Settings → Account and choose **Continue with ChatGPT** to sign in through your browser (a preview of OpenAI's Sign in with ChatGPT for open-source apps, v0.9.0 and later). It is for a desktop build: the CLI has no browser to open and refuses `--provider chatgpt`. The sign-in keeps a refresh token in the keychain (the `chatgpt_refresh_token` entry of the `secrets` item) and a `chatgpt/registration.json` in the app config folder; see `docs/specs/2026-10-10-chatgpt-subscription-sign-in.md` and the "ChatGPT in the desktop" section of `docs/architecture.md`.

---

## 3. Development Workflow

### Daily Dev Loop

```bash
# Start the dev server with hot reload
pnpm tauri:dev

# In a separate terminal — watch frontend tests
pnpm --filter @edytlab/desktop test:watch

# In another terminal — watch Rust tests for a specific crate
cargo test -p ai -- --test-threads=1
```

### Branch Naming

```
feat/    → feature branches    → claude/feature/<short-kebab-summary>
fix/     → bug fix branches    → claude/fix/<short-kebab-summary>
```

Always branch off latest `origin/main`:
```bash
git fetch origin
git checkout -b claude/feature/my-feature origin/main
```

### Commit Convention

Commits follow [Conventional Commits](https://www.conventionalcommits.org/):

```
feat(ai): add OpenAI streaming state machine
fix(tools): normalize tool rejects NaN LUFS target  
refactor(session): extract diff logic to own module
docs: update architecture diagram for Phase 2
test(tools): add edge cases for cut_range bounds
ci: pin Node 20 in release matrix
```

Allowed prefixes: `feat`, `fix`, `ci`, `chore`, `docs`, `test`, `refactor`.

### Making a Frontend Change

1. Edit files under `apps/desktop/src/`
2. Vite HMR reloads the WebView automatically — no restart needed for UI changes
3. Run `pnpm --filter @edytlab/desktop typecheck` to typecheck (`tsc -b` over the app, its tests and `vite.config.ts` — bare `tsc --noEmit` checks nothing, because the root `tsconfig.json` is a solution file with no inputs of its own)

### Making a Rust Change

1. Edit files under `crates/` or `apps/desktop/src-tauri/`
2. `pnpm tauri:dev` will detect the change, recompile Rust, and restart the Tauri shell
3. Full recompile takes 5–30 seconds depending on the changed crate

### Adding a New Tauri Command

1. Add the function to the file in `apps/desktop/src-tauri/src/commands/` for its concern (`project.rs`, `tracks.rs`, `agent.rs`, ...), or a new file there, and re-export it from `commands/mod.rs` with a `pub use` line (`lib.rs` registers it as `commands::name`)
2. Add the `#[tauri::command]` attribute. If the command takes a lock a running tool can hold, it must not run on the main thread: make it an `async fn` (#421), and do the waiting inside `blocking(&state, |state| ..)` so it happens on Tokio's blocking pool and not on one of the async runtime's few workers (#498). `src-tauri/tests/main_thread_commands.rs` fails a synchronous command when its body, or the body of a function or method it calls (matched by name), does either of these:
   - names the `dispatcher` or `clipboard` field of `Workspace`, however the lock is then taken: `state.dispatcher.lock()`, `lock_std(&state.dispatcher, ..)`, `let d = &state.dispatcher`
   - reaches the session store with `store_handle()` or `lock_std(&store, ..)`

   So a command that calls `run_track_tool`, `Workspace::all_tool_names` or `apply_blacklist` fails too. The scan reads the `.rs` files directly in `src-tauri/src/`. It does not see a call through a closure or a trait object, `Workspace` taken apart by a pattern (`let Workspace { dispatcher, .. } = ..`), or a function in another crate that locks for itself.

   The same test fails an `async` command that does either of those outside a `blocking(..)` or `spawn_blocking(..)` call: a `std` lock blocks the thread, so a command left waiting in its task holds a worker until the lock is free, and enough of them leave none to run any async command. The agent rebuild (`rebuild_agent` and the two it is made of) is exempt from that scan, because it takes no lock a tool holds, only clones the handles; but `rebuild_agent` waits on the agent's own `tokio` mutex, which `send_message` holds for a whole turn. A command that is in the session's line (see below) must therefore not call it: use `rebuild_agent_soon`, as `open_project` does, which rebuilds at once if no turn is running and otherwise leaves the rebuild to run when the turn ends. `tests/blocking_commands.rs` shows both effects: the runtime with one worker, and `open_project` answering while a turn holds the agent.

   Whatever edits the session also has to be sent in order by the frontend. Add it to `apps/desktop/src/lib/sessionCommands.ts` (an entry of `edits`, which says what head it returns and what it reads again, or of `moves`) and send it through `useSession`'s `edit` or `move`: they put it in the session's line, one turn at a time, with its head adopted inside the turn, so two edits made in quick succession cannot apply or be answered the wrong way round (#498). Only `useSession` may import `sessionCommands.ts` (`sessionBoundary.test.ts`), which is what keeps a handler from going round the line.
3. Register in `tauri::Builder::invoke_handler` in `lib.rs`
4. Add a matching TypeScript wrapper in `apps/desktop/src/lib/tauri-bridge.ts` (a command that changes the session goes in `apps/desktop/src/lib/sessionCommands.ts` instead, above)
5. Update [API Reference](./api-reference.md) and the site's `website/lib/docs/api-data.ts`, and give the fake backend (`apps/desktop/e2e/backend.ts`) an answer for it, taken from the command's own body

---

## 4. Project Structure Deep Dive

### `apps/desktop/src/` (Frontend)

```
src/
├── App.tsx                   # Root component, global keyboard handlers, state wiring
├── main.tsx                  # React root mount
├── components/
│   ├── ABCompareBar.tsx       # A/B compare mode controls
│   ├── AgentProfilesEditor.tsx
│   ├── CapabilitiesMenu.tsx   # + button for capabilities
│   ├── Chat.tsx               # Chat panel, message streaming
│   ├── EmptyState.tsx         # No-audio-loaded state
│   ├── ErrorBanner.tsx        # Error display with recovery CTA
│   ├── GraphView.tsx          # DAG visualization (@xyflow)
│   ├── LabelLane.tsx          # The lane labels are typed into, below the tracks
│   ├── MarkerLayer.tsx        # Timeline annotations overlay
│   ├── McpServersEditor.tsx
│   ├── MemoryEditor.tsx
│   ├── MessageBubble.tsx      # Single chat message + tool badges
│   ├── RenderWarningsNotice.tsx # Stored effects a render leaves out (ErrorBanner, warning tone)
│   ├── Ruler.tsx              # Timeline ruler (time markers)
│   ├── Settings.tsx           # Settings modal (all config)
│   ├── ShortcutsOverlay.tsx   # ? key shortcut display
│   ├── SkillsEditor.tsx
│   ├── ThinkingIndicator.tsx  # Agent working indicator
│   ├── Timeline.tsx           # WaveSurfer waveform + controls
│   └── ToolBadge.tsx          # Tool call badge in messages
├── lib/
│   ├── tauri-bridge.ts        # Type-safe IPC + event wrappers
│   ├── confirmAction.ts       # Confirm dialog that works in the packaged app (never window.confirm)
│   ├── file-open.ts           # Audio file picker + drag-drop
│   ├── graph.ts               # Graph layout (dagre), path steps for the graph
│   ├── headTrail.ts           # The path taken through history: undo/redo targets
│   ├── keychainNotice.ts      # The banner's words, for the launch banner and a Save that fell back
│   ├── heldControls.ts        # The lane controls the user holds over the session's track list (#596)
│   ├── renderWarnings.ts      # The words for a render's left-out effects
│   ├── sessionCommands.ts     # Every session-changing command, and what it returns and changes (only useSession imports it)
│   ├── sessionReads.ts        # The session's reads as queries: tracks, graph, labels, transcript, warnings
│   └── undoRedo.ts            # Undo/redo chords, text-entry check
└── __tests__/
    ├── App.undoRedo.test.ts
    ├── ShortcutsOverlay.test.tsx
    └── ...
```

### `apps/desktop/src-tauri/src/` (Rust Shell)

```
src/
├── commands/      # The #[tauri::command] functions (~110 of them), one file per concern; `mod.rs` re-exports `CommandError`, `CmdResult` and `lock_std` (now in `app_core::error`) and holds `blocking`
├── lib.rs         # Builder, command registration, startup; re-exports the modules that live in `crates/app-core` under their old paths
└── main.rs        # Entry point
```

### `crates/app-core/src/` (the application's state and logic, no Tauri; ADR 0012)

```
src/
├── agent_settings.rs # Provider settings, their one save and the one producer of the agent (ADR 0005)
├── archive.rs        # A whole project as one ZIP, written as a stream (#1389)
├── bundled_skills.rs # Keeps the skills that ship in the app current in ~/.edytlab/skills/ (#574, #631)
├── chatgpt.rs     # Sign in with ChatGPT in the desktop: the session, its commands' state, keychain token store, `chatgpt://status` (#474)
├── commands/         # The command bodies that moved out of the desktop crate, one file per family (ADR 0013)
├── compare.rs     # The open A/B compare and the previews it holds (#575)
├── crash_reports.rs # Opt-in crash reports: the Sentry client, its scrubber and transport, the panic hook (#958)
├── error.rs       # `CommandError`, `CmdResult`, `lock_std`, `edytlab_home`, `no_agent_error`
├── events.rs      # agent://… event names and payloads
├── host.rs           # The `Host` trait: what the core needs from the program it runs in (ADR 0013 §3)
├── lane_peaks.rs     # The lanes' outlines, kept between calls (#1207)
├── lib.rs            # The crate root: the module list; nothing here may depend on Tauri
├── mcp_tool.rs    # Wraps MCP server tools as `tools::Tool`
├── open_project.rs # The open project: open, switch, reads, edits, renders (ADR 0006)
├── pre_manifest_skills.json # Hashes of the bundled skills shipped before the manifest; frozen
├── project.rs     # Project metadata, view state, recents, Save As's copy
├── punch.rs       # The punch-in's take and its monitor
├── reclaimer.rs   # Background cap on a project's derived audio
├── registry.rs       # The name-to-function table of every command (ADR 0013 §2)
├── runtime.rs     # Where background tasks run: the host's runtime, or the crate's own
├── secrets.rs        # `SecretStore`: every secret slot the core reads or writes (ADR 0013 §3)
├── settings.rs    # ~/.edytlab/settings.json: Plan first (#569) and Send crash reports (#958), kept across a restart
├── state.rs       # Workspace
├── support.rs     # `ProjectInfo`, the batch-load and render-warning shapes, the orphan sweep
└── window_mix.rs  # The mix the window plays and the preview-cache entry it holds (#607)
```

`Workspace` (defined in `state.rs`; abridged — read the struct for the directory fields):
```rust
pub struct Workspace {
    pub agent:                    Arc<tokio::sync::Mutex<Option<Agent>>>,
    pub dispatcher:               Arc<Mutex<ToolDispatcher>>,
    pub store:                    Arc<Mutex<Option<LiveStore>>>, // only `session`'s registry makes a LiveStore (#566)
    pub project_dir:              Arc<Mutex<Option<PathBuf>>>,
    pub api_key:                  Arc<Mutex<Option<String>>>,
    pub active_provider:          Arc<Mutex<String>>,
    pub active_model_by_provider: Arc<Mutex<HashMap<String, String>>>,
    pub plan_gate:                ai::PlanGate, // the plan card's one-answer wait (ADR 0002)
    pub selection:                Arc<Mutex<Option<Range>>>,
    pub clipboard:                Arc<Mutex<Option<tools::Clipboard>>>,
    pub memory:                   Arc<Mutex<Option<Arc<MemoryStore>>>>,
    pub skills:                   Arc<Mutex<SkillLibrary>>,
    pub agent_profiles:           Arc<Mutex<ProfileLibrary>>,
    pub mcp_config:               Arc<Mutex<McpConfig>>,
    pub mcp:                      Arc<McpRegistry>,
    // …
}
```

### `crates/ai/src/` (AI subsystem)

```
src/
├── lib.rs          # Agent, LlmConfig, AgentEvent, TurnResult
├── agent_loop.rs   # Tool-calling state machine
├── anthropic.rs    # Canonical message/stream types
├── approval.rs     # The approval gate shared by a plan and a held first edit (Plan first)
├── chat_completions.rs  # The chat-completions wire format (OpenAI's, also spoken by Groq, Gemini and Ollama)
├── chatgpt/        # Sign in with ChatGPT: protocol rules, registration store, session (#474; the desktop calls it from `crates/app-core/src/chatgpt.rs`, shipped in v0.9.0)
├── context_window.rs  # "The model's context is too small" error (#395)
├── conversation.rs # Conversation history and the ordered completion of a tool step
├── credential.rs   # What a request is authenticated with and how it is sent (#474)
├── exchange.rs     # One step of a turn, as a port with two adapters (ADR 0007)
├── keychain/       # mod.rs: the store-neutral types (`Persistence`, `KeychainError`); os.rs: secrets in one OS-keychain item (`secrets`) via keyring, settings in a JSON file (ADR 0009), behind the default `os-keychain` feature, which `edytlab-server` leaves off
├── models.rs       # Model catalogue + 10-min TTL cache
├── oauth/          # Generic OAuth 2.0 / OpenID Connect client: PKCE, loopback listener, OIDC checks, token endpoint (#474)
├── one_shot.rs     # The classifier and plan requests, per wire format (ADR 0007)
├── plan_gate.rs    # The plan gate: one oneshot per card, one answer, a timeout (ADR 0002)
├── prompt.rs       # System prompt construction
├── provider.rs     # LlmProvider trait + 6 implementations (Anthropic, OpenRouter, OpenAI, Groq, Gemini, Ollama; the ChatGPT one is in chatgpt/provider.rs)
├── responses.rs    # OpenAI Responses API codec (#474; the `chatgpt` provider uses it)
├── session_context.rs  # Per-turn context: head, tracks, buses, master chain, selection, markers; written within a byte budget (#573)
├── tool_selection.rs   # The slim tool set sent to small-context models
├── validate.rs     # API key validation (1-token probe)
└── wire.rs         # One codec per wire format (ADR 0007)
```

---

## 5. Running Tests

### Full Test Suite (CI-equivalent)

```bash
# Rust (once: cargo install cargo-nextest --locked)
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo nextest run --workspace --profile ci
cargo test --workspace --doc

# Frontend
pnpm --filter @edytlab/desktop test
pnpm --filter @edytlab/desktop test:slow-scheduler
pnpm --filter @edytlab/desktop typecheck

# Frontend in Chromium (Playwright); once: pnpm --filter @edytlab/desktop exec playwright install chromium
pnpm --filter @edytlab/desktop typecheck:e2e
pnpm --filter @edytlab/desktop test:e2e
```

> **Why nextest?** CI runs each test in its own process (`.config/nextest.toml`, profile `ci`), which isolates the tests that share global state, such as `crates/ai`'s model-catalogue cache. nextest does not run doctests, hence the second command. Plain `cargo test --workspace` also works locally, but tests in one binary share a process: add `-- --test-threads=1` to serialize them.

### Targeted Test Runs

```bash
# Single crate
cargo test -p ai
cargo test -p tools
cargo test -p session

# Single test function
cargo test -p tools test_normalize_rejects_nan

# Frontend tests only
pnpm --filter @edytlab/desktop test

# Frontend in watch mode
pnpm --filter @edytlab/desktop test:watch

# TypeScript only
pnpm --filter @edytlab/desktop typecheck
```

### Test Organization

| Layer | Framework | Location |
|-------|-----------|---------|
| Rust unit tests | `cargo test` | `#[cfg(test)]` mod in each file |
| Rust integration tests | `cargo test` | `tests/` in each crate |
| Frontend unit tests | Vitest | `apps/desktop/src/__tests__/` |
| Frontend in a real browser | Playwright (Chromium), IPC faked by `e2e/backend.ts` | `apps/desktop/e2e/` |
| HTTP mock tests | `wiremock` | `crates/ai/tests/` |

### Writing New Tests

**Rust tools tests** — drive the tool through a real dispatcher over a temporary store, as `crates/tools/tests/tools_integration.rs` does (there is no shared test-helper module):
```rust
use serde_json::json;
use tempfile::TempDir;
use tools::{ToolContext, ToolDispatcher, ToolResult};

#[test]
fn gain_needs_a_session() {
    let tmp = TempDir::new().unwrap();
    let mut store = session::Store::open(tmp.path()).unwrap();
    let mut clipboard: Option<tools::Clipboard> = None;
    let mut ctx = ToolContext {
        store: &mut store,
        user_message: "",
        clipboard: &mut clipboard,
        allowed_tools: None,
    };
    let result = ToolDispatcher::default_dispatcher()
        .invoke("gain", json!({ "track": 0, "db": 3.0 }), &mut ctx)
        .unwrap();
    assert!(matches!(result, ToolResult::Error(_)));
}
```

`session::Store::open` is the raw open, which asks the registry of live stores nothing: it exists only in `session`'s test build and under its `raw-open` feature, which `tools`, `ai`, the CLI and the desktop crate enable in `[dev-dependencies]` only. A test over a temporary folder can use it; shipped code opens a project with `Store::open_shared` (the project the window has), `Store::open_private` (a folder of its own) or `Store::open_read_only`, and `crates/session/tests/no_unregistered_open.rs` fails a raw open outside test code (see [architecture.md](./architecture.md#off-lock-tools)).

**Frontend Vitest tests** — use `@testing-library/react`:
```typescript
import { render, screen } from "@testing-library/react";
import { ShortcutsOverlay } from "../components/ShortcutsOverlay";

test("renders shortcuts table when open", () => {
  render(<ShortcutsOverlay open onClose={() => {}} />);
  expect(screen.getByRole("dialog")).toBeInTheDocument();
  expect(screen.getByText("Play / Pause")).toBeInTheDocument();
});
```

---

## 6. Debugging

### Frontend Debugging

**DevTools in Tauri dev mode:**
Right-click anywhere in the window → "Inspect Element" (macOS/Linux) or press `F12` (Windows). Full Chrome DevTools available.

**Console logging:**
```typescript
console.log("debug:", value);  // Appears in DevTools console
```

**Tauri event debugging:**
```typescript
import { transport } from "./lib/transport"; // the only seam to @tauri-apps (src/lib/transport)
transport.listen("*", (event) => console.log("tauri event:", event));
```

### Rust Debugging

**`tracing` crate** — the Rust crates emit `tracing` events, but neither the desktop app nor `edytlab-cli` installs a subscriber (there is no `tracing-subscriber`, `env_logger` or log plugin in the dependency tree), so those events are currently discarded and `RUST_LOG` has no effect. Until a subscriber is added, use `eprintln!` / `dbg!` for ad-hoc output; it appears in the terminal where `tauri:dev` is running.

**Breakpoints:**
Attach a native debugger (LLDB on macOS, WinDbg on Windows) to the running `edytlab` process. Or use `println!` / `dbg!` macros for quick inspection.

**Printing SessionState:**
```rust
// All core types implement Debug
println!("{:#?}", store.get(head_id)?);
```

### Diagnosing IPC Errors

All Tauri command errors surface as rejected Promises in TypeScript. The error message is the string from the Rust `Err(String)` return:

```typescript
try {
  await bridge.renderFinal(nodeId);
} catch (e) {
  console.error("render failed:", e);  // e is the Rust error string
}
```

On the Rust side, the `CmdResult<T>` alias means:
```rust
type CmdResult<T> = Result<T, String>;
// Any Err(_) here becomes a thrown JS error
```

### Common Debug Patterns

**WaveSurfer "No audio loaded" error:**
```typescript
// Guard before any zoom call
if (!wsRef.current || duration === 0) return;
wsRef.current.zoom(level);
```

**Undo/redo not working, or going to the wrong node:**
Undo and redo read the path the user took through `peekUndo()` / `peekRedo()` from `useSession`, never `node.parent` alone (a state reached again keeps its first parent, #398). Any code that moves the head must go through `setHeadLocal(id)` (an edit, an agent step, a graph click) or `resetHead(id)` (a different project); a head moved any other way is one the path does not know about. After a `set_head_to` that you made yourself, call `stepBack(from, to)` / `stepForward(from, to)`.

**Keyboard shortcut firing twice:**
Two `window.addEventListener("keydown")` handlers both firing. Add a guard:
```typescript
if (showShortcuts) return;  // Don't handle shortcuts when overlay is open
```

---

## 7. Building for Release

### Unsigned Dev Builds (automated)

Dev builds are created automatically by `auto-release.yml` when a push to `main` passes CI, at most one every 4 hours (`DEV_BUILD_MIN_HOURS`): a green main run inside that window tags nothing, and the first green one after it builds the newest commit. No manual steps needed. The workflow:

1. CI passes on `main`
2. `auto-release.yml` triggers, tags `v<version>-dev.<ci_run_number>`
3. Dispatches `release-dev.yml`
4. `release-dev.yml` builds unsigned bundles for macOS (universal), Windows and Linux (`.deb` + AppImage), each carrying the pinned ONNX Runtime (fetched by `scripts/fetch-ml-runtime.sh` and placed by the `tauri.ml-runtime.<os>.conf.json` overlay; on Windows with the Visual C++ runtime DLLs it imports)
5. Checks every installer with `scripts/installer-ml-runtime.py check`: the runtime and its notices are where the app looks, byte for byte, and the app binary from that installer, run with `--ml-runtime-status`, loads it and calls it bundled. Only then does it attach the same files to a GitHub Release, created as a draft
6. The `publish` job flips it out of draft once the whole matrix is green, so
   the prerelease is public without a manual step. It is marked `prerelease`
   with `make_latest=false`, so it never becomes the Latest release. A draft
   is what a *failed* matrix leaves behind.
7. A newer auto dev build cancels an older one still running, and the
   cancelled run deletes its own draft. Only auto-release's dispatches cancel
   each other; a real release or a manual dispatch is never cancelled.

To try the release build on a branch without releasing anything, dispatch
`release-dev.yml` on that branch with `dry_run: true` (the `tag` input is
required by the form but unused). Every leg builds and checks its installers
and keeps them as a workflow artifact for 5 days; no tag, release or upload is
made.

### Signed Mac Build

Requires Apple Developer Program membership + signing secrets in GitHub.

**Required secrets:**
- `APPLE_CERTIFICATE` (base64-encoded .p12)
- `APPLE_CERTIFICATE_PASSWORD`
- `APPLE_SIGNING_IDENTITY` (e.g., "Developer ID Application: Your Name (TEAMID)")
- `APPLE_TEAM_ID`
- `APPLE_ID` (for notarization)
- `APPLE_PASSWORD` (app-specific password)

Trigger `release-signed.yml` via GitHub Actions manual dispatch. None of these secrets (nor the Windows ones below) are provisioned yet, so every release so far is unsigned ([#386](https://github.com/laadtushar/edytlab/issues/386)). A versioned but unsigned release — every one so far, v0.2.0 onward — comes from dispatching `release-dev.yml` with `channel: release`.

### Signed Windows Build

Requires a code signing certificate + DigiCert timestamp authority.

**Required secrets:**
- `WINDOWS_CERTIFICATE` (base64-encoded .pfx)
- `WINDOWS_CERTIFICATE_PASSWORD`

See [`docs/packaging-windows.md`](./packaging-windows.md) for SmartScreen reputation details.

### Bundle Targets

Defined in `apps/desktop/src-tauri/tauri.conf.json`:

```json
"bundle": {
  "targets": ["app", "dmg", "msi", "nsis", "deb", "appimage"]
}
```

**Do not** set `"targets": "all"` — it silently drops installer formats under certain build configurations.

### Versioning

App version is **canonical** in `apps/desktop/src-tauri/tauri.conf.json`:
```json
"version": "0.10.1"
```

The other manifests mirror it, and `apps/desktop/src/__tests__/appVersion.test.ts` fails if any drifts. When bumping a version:
1. Update `tauri.conf.json`
2. Update the root `package.json`, `apps/desktop/package.json` and `website/package.json`
3. Update `[workspace.package] version` in the root `Cargo.toml` (every crate, the desktop one included, inherits it)
4. Add the entry to `website/app/changelog/page.tsx`
5. Commit as `chore(release): X.Y.Z`

### Third-party licences

Every installer carries `licenses/THIRD_PARTY_NOTICES.txt` (in the resource directory, from `bundle.resources` in `tauri.conf.json`), and Settings → Account → Open source licences shows it (the `third_party_notices` command reads that one file). It is a generated, committed file: `apps/desktop/src-tauri/licenses/THIRD_PARTY_NOTICES.txt`. Do not edit it by hand.

It is made by `scripts/third-party-notices/generate.mjs` from:

- `preface.txt` and `credits.txt` (hand-written, in the same folder): what the file is, the code the Rust crates were derived from (Whisper, Demucs, pyannote.audio, SciPy, torchaudio, Kaldi) with their licence texts, the models the app can download and who made them, and the test data;
- the JavaScript packages that are in the production bundle, from `vite build` with `rollup-plugin-license` (switched on only by `EDYTLAB_NOTICES_JSON`, so a normal build is unchanged), plus the font and CSS packages the bundle pulls in without a JavaScript import (`CSS_AND_FONT_PACKAGES` in the script; it fails if an `@fontsource` dependency is missing from it). A package whose licence is outside the script's allow-list, or that ships no licence text, stops the script;
- the Rust crates of `edytlab-desktop` for every installer target, from `cargo-about` (`about.toml`, `about.hbs`): no dev- or build-dependencies, cross-checked against `cargo tree` for every target (a crate that is linked and that `cargo-about` dropped, as it does the macOS-only `security-framework` of `keyring`, gets its licence files read directly and printed in its own section), one block per distinct licence text so a crate's own copyright line is kept, an MPL-2.0 source availability section, and the NOTICE file of any crate that ships one. `about.toml` lists the only licences allowed (`accepted`); a dependency under any other (a GPL, an LGPL, an EPL, an unknown one) makes the generator fail instead of being added, and that is a decision for the project owner. Its `clarify` entries name a crate's licence file by SHA-256 where `cargo-about` does not find it by itself; a crate release that changes the file stops matching and falls back to the standard text (the file then says "no licence file in the crate" and names the Cargo.toml authors).

To regenerate after a dependency change:

```bash
cargo install --locked cargo-about@0.9.2 --features cli   # the version in generate.mjs and notices.yml
pnpm install --frozen-lockfile
node scripts/third-party-notices/generate.mjs             # --check only compares
```

It takes about a minute (it builds the frontend into a temporary folder and reads every crate's licence files with `--offline`). The `Notices` workflow (`notices.yml`) runs `generate.mjs --check` on PRs that change `Cargo.lock`, a `Cargo.toml`, `pnpm-lock.yaml`, `apps/desktop/package.json`, `vite.config.ts`, the notices inputs or the file itself, and fails when the committed file is not what a fresh run writes. Because a version number is in the file, **every dependency bump (a Dependabot PR too) needs the file regenerated and committed.** `scripts/installer-ml-runtime.py check` then fails a release build whose installer lacks the file or carries a different one, and `apps/desktop/src-tauri/tests/third_party_notices.rs` pins the rest (the resource entry, the sections, the `cargo-about` version).

How each obligation FOSSA lists for the licences in the dependency graph is met:

| Obligation | Licences that ask for it | What edytlab does | Where to see it |
|---|---|---|---|
| Include License | MIT, Apache-2.0, BSD-2-Clause, BSD-3-Clause, ISC, Zlib, Unicode-3.0, CDLA-Permissive-2.0, OFL-1.1, MPL-2.0 | The full text of every licence file, for the Rust crates, the JavaScript packages, the fonts and the code the Rust crates were derived from, in the file every installer carries and Settings shows | `THIRD_PARTY_NOTICES.txt`; `installer-ml-runtime.py check` |
| Include Copyright | the same | One block per distinct licence file, not per licence name, so each file's copyright line is kept; `clarify` entries for files `cargo-about` misses; for the few crates that ship no licence file, the Cargo.toml authors; the ported upstreams with their copyright lines | `about.toml`, `about.hbs`; `generate.mjs`; CREDITS in the file |
| Rename | OFL-1.1 with a Reserved Font Name; licences that forbid the original name on a modified version | Nothing shipped is modified, so nothing is renamed. The Geist fonts are shipped as `@fontsource-variable` publishes them and declare no Reserved Font Name; the crates and packages are used as published; no `[patch]`, vendored crate, `patchedDependencies` or copied third-party source file is in a shipped build. The only verbatim copies of upstream code are Python test-fixture scripts (not shipped), and they carry their licence and state their changes | `git grep '\[patch'`; the licence texts; the headers of the `make_*_fixture.py` and `reference.py` files |
| Include Notice | Apache-2.0 section 4(d) | A NOTICE file in a dependency is reproduced: the generator reads `NOTICE*` from every crate in the graph and every bundled JavaScript package. None ships one today (the file says so); ONNX Runtime and the Visual C++ runtime keep their own notices beside it | "NOTICE FILES OF RUST CRATES" in the file; `licenses/onnxruntime/`, `licenses/vc-runtime/` |
| State Changes | Apache-2.0 section 4(b), MPL-2.0, and the MIT and BSD code edytlab translated | No third-party file is modified: crates and packages are used as published. The Rust modules derived from Whisper, Demucs, pyannote.audio, SciPy and torchaudio are new files that start with a comment naming the upstream, its licence and copyright, and the change (translated to Rust); the three Python fixture scripts that copy upstream functions say what they changed and carry the licence | the first lines of `crates/ml-whisper/src/{mel,decode,segments,timing}.rs`, `crates/ml-demucs/src/{separate,spec}.rs`, `crates/ml-diarize/src/{cluster,frames,pipeline,fbank}.rs`; CREDITS section B |
| Give Credit | CC-BY-4.0 (the WeSpeaker model, the AMI recording), OFL-1.1, and every upstream above | A CREDITS section: the code, the models the app downloads on request and their licences, the test data; the fonts and the libraries by name and version | CREDITS in the file; `crates/ml-diarize/tests/fixtures/AMI-LICENSE.md`; the Terms page |
| Include Original | BSD-3-Clause, ISC, Zlib, Unicode-3.0, CDLA-Permissive-2.0 (original notice and licence text kept unmodified). Python-2.0, W3C, NCSA, Mulan PSL, MIT-0, Unlicense are not in the graph | Texts are copied as the crate or package ships them (only line endings and trailing blanks are normalised); a licence outside `about.toml`'s `accepted` list fails the build of the file | `about.toml`; `generate.mjs` |
| Disclose Source | MPL-2.0 section 3.2 (cssparser, dtoa-short, option-ext, selectors, symphonia) | A "Source availability (MPL-2.0)" section with each crate's name, version, crates.io page, download address and repository; none is modified; edytlab's own source is public on GitHub. No GPL, LGPL or EPL crate is in the graph (`accepted` would stop it) | the last section of the file |

---

## 8. CI Pipeline

### Workflow: `ci.yml`

**Trigger:** Push to `main` + all PRs.

**`changes` job:** decides whether the macOS and Windows `build` legs have work. On a PR whose changed files are all under `website/`, `marketing/` or `docs/`, or are root-level `*.md`, `docs.json` or `.mintignore`, those two legs skip their steps (the check still reports Success). The Linux leg always runs in full, because several Rust tests read the site and the docs. `frontend (test)` and `e2e (chromium)` skip their steps the same way on a PR that touches only `marketing/`, `docs/` (except `docs/api-reference.md`, which a frontend test reads), root-level `*.md`, `docs.json` or `.mintignore`; the other jobs always run.

**`build` job — matrix:** macOS 15 (arm64) · Windows latest (x86_64) · Ubuntu 24.04 (x86_64).

1. Install platform build deps (Linux only: GTK, WebKit, AppIndicator, libssl, libasound2)
2. Windows only: pick the fixed volume with the most free space, set up a Dev Drive (ReFS) mounted at `<workspace>/target` with its VHDX there (`samypr100/setup-dev-drive`), and print every volume (a later step prints them again after the tests)
3. Install Rust toolchain (from `rust-toolchain.toml`)
4. Cache cargo registry + `target/` (`Swatinem/rust-cache`, keyed per platform; saved from `main` only, so a PR restores `main`'s cache and never uploads its own, #610)
5. `cargo fmt --all --check` (Linux leg only)
6. `cargo clippy --workspace --all-targets -- -D warnings` (every leg: the `cfg(target_os)` code differs per platform)
7. Install `cargo-nextest` (`taiki-e/install-action`, pinned) and run `cargo nextest run --workspace --profile ci` (settings in `.config/nextest.toml`: a process per test, all failures reported, a 20-minute kill for a hung test, no retries)
8. `cargo test --workspace --doc --no-fail-fast` (nextest does not run doctests)
9. Linux leg only: fetch the pinned ONNX Runtime (`scripts/fetch-ml-runtime.sh linux-x64`, cached by the hash of `apps/desktop/src-tauri/ml-runtime.json`) and run `ml-pipeline`'s ignored `cache_smoke`, `runtime_bundle_real` and `onnx_session_builder` tests against it with `ORT_DYLIB_PATH` set (see [Environment Variables](#9-environment-variables))

The job sets `CARGO_PROFILE_DEV_DEBUG=0` and `CARGO_PROFILE_TEST_DEBUG=0` (no debug info; fewer bytes to link and to cache). To run the suite as CI does on your machine: `cargo install cargo-nextest --locked`, then `cargo nextest run --workspace --profile ci` and `cargo test --workspace --doc`.

**`frontend (test)` job** (Ubuntu only): `pnpm install --frozen-lockfile`, `pnpm --filter @edytlab/desktop test`, `test:slow-scheduler`, then `pnpm --filter @edytlab/desktop build` (`tsc -b` + `vite build`), then the script tests no other job runs: `node --test` over `apps/desktop/e2e-native/*.test.mjs` and the Python unittest files `scripts/test_installer_ml_runtime.py` and `scripts/word-timing-eval/test_prepare.py` (#1211).

**`e2e (chromium)` job** (Ubuntu only): installs Chromium for Playwright, then `typecheck:e2e` and `test:e2e` against a production build of the frontend.

**`native (linux, trial)` job** (Ubuntu only, #1345): builds the debug desktop app with `pnpm tauri build --debug --no-bundle` and runs four native stories (`1-first-launch`, `3-new-project`, `4-playback-keys`, `4-clips-move-remove`) in the real WebKitGTK webview through tauri-driver, under Xvfb. It does not count toward green yet: a failure shows on its own check but does not fail the CI run.

**`website (test)` job:** in `website/`, `pnpm install --frozen-lockfile --ignore-workspace`, `pnpm test`, `pnpm typecheck`, `pnpm lint` (`eslint .`) and `pnpm build` (`next build`).

**Important:** CI concurrency cancels in-flight PR runs but **never a main run that has started** — `auto-release.yml` waits on the `workflow_run` completion event. Main runs share one group with `cancel-in-progress: false`, so one runs and one waits, and GitHub cancels a *pending* run when a newer push queues: a burst of merges runs CI on the commit already running and the newest one, and the commits in between (each tested as a PR) get no main run. `coverage.yml` does the same.

### Workflow: `audit.yml` (Audit)

`cargo audit` scans `Cargo.lock` against the RustSec advisory database: weekly (Monday 06:23 UTC), on `workflow_dispatch`, and on PRs that change `Cargo.lock` or a `Cargo.toml`. A vulnerability fails it; an unmaintained, unsound or yanked crate only warns. There is no `ignore` list: clear a red run by bumping the crate (`cargo update -p <crate> --precise <version>`). The `cargo-audit` version is pinned in the workflow's `CARGO_AUDIT_VERSION`. A second job, `pnpm audit`, runs on the weekly and dispatched runs only (never on a PR): `pnpm audit --prod --audit-level high` on the root workspace's lockfile and on `website/`'s, failing on a high or critical advisory in a production dependency (#1214).

It is a workflow of its own, not a `ci.yml` job, and it does not run on push: `auto-release.yml` waits only on the run named "CI", so an advisory published on a quiet day can never turn that run red and skip a dev release. Do not make it a required check, since a PR its path filter skips would wait on it forever.

### Workflow: `notices.yml` (Notices)

`generate.mjs --check`: regenerates the third-party notices (see "Third-party licences" above) into a temporary file and fails when the committed `THIRD_PARTY_NOTICES.txt` differs. It runs on PRs and on pushes to `main` that change a lockfile, a `Cargo.toml`, `apps/desktop/package.json`, `vite.config.ts`, anything under `apps/desktop/src/` (a new import changes which packages are in the bundle), the notices inputs or the file, weekly (Monday 06:47 UTC), and on `workflow_dispatch`. The `cargo-about` version is pinned in `CARGO_ABOUT_VERSION` (and in `generate.mjs`; a test holds them equal) and the binary is cached by it. Like `audit.yml` it is a workflow of its own, not a `ci.yml` job, and nothing waits on it, so a dependency bump that has not been regenerated yet, or a registry outage, can never turn the run `auto-release.yml` waits on red. Do not make it a required check.

### Workflow: `ml.yml` (ML)

The tests that need the real speech model and the real ONNX Runtime, on
Linux, with `--ignored`, against the pins in
`apps/desktop/src-tauri/ml-runtime.json` and `crates/ml-pipeline/models.json`
(about 22 MB of runtime and 139 MB of model, both from third parties):

- `ml-pipeline`: `onnx_session_builder` (the shared session builder runs a model; needs only the runtime) and `model_real_download` (the downloader against huggingface.co);
- `ml-whisper`: `transcribe_known_words`, the two ignored tests of `transcribe_smoke`, and the lib test that a decoder step does not copy its key-value cache (#657);
- `tools`: `transcribe_end_to_end` (the `transcribe` tool on the real model,
  through a session, #668) and `transcribe_load_errors` (needs only the runtime);
- `ml-diarize`: `real_model` (the speaker model, 32.5 MB, on a 40 s excerpt of the AMI corpus, #168);
- `tools`: `diarize_end_to_end` (the `diarize` tool on that excerpt, through a session, #168);
- a second job, `stems`, beside the first so that its minutes overlap: `ml-demucs` `onnx_split` (the stem pipeline on the real runtime with a committed model that has the pinned graph's ports and none of its network) and `real_model` (the pinned htdemucs, 171 MB, on a fixture mixed from known stems: each stem's SDR, the realtime factor, and five minutes of audio with the peak memory, #385).

**Trigger:** `workflow_dispatch` only. It does not run on push, on a pull
request or on a schedule, so a run is always someone's choice. Dispatch it
from the Actions tab (ML, Run workflow, pick the branch) or with
`gh workflow run ml.yml --ref <branch>`, then `gh run watch`. (GitHub lists a
workflow for dispatch only once its file is on the default branch, so a change
to `ml.yml` itself can be tried on a branch only after a version of the file
has merged; to try the test steps on a branch before that, run the commands
in [Running the model tests locally](#running-the-model-tests-locally).)

**Caches:** the runtime and the model are cached under keys made from their
manifests (`hashFiles` of `ml-runtime.json` and of `models.json`), so changing
a pin misses. The two fetch steps run on a hit as well and check what was
restored against the manifest: a file whose size or SHA-256 is not the pinned
one is deleted and downloaded again, and that download is checked in turn. A
damaged cache therefore costs a download and does not fail the run; a download
that is not the pin fails the step, with nothing left under the file's name.
`crates/tools/tests/ml_workflow.rs` runs the model script against a damaged
folder to hold that.

It is a workflow of its own, not a `ci.yml` job, for the reason `audit.yml` is:
`auto-release.yml` waits on the run named "CI", and a failure here (a pin that
upstream removed) must not skip a release. Do not make it a required check.
`ml_workflow.rs` also keeps it dispatch-only, pins its actions to release tags
and checks that the tests it names exist and are ignored. No secrets are needed.

### Workflow: `auto-release.yml`

Fires when `ci.yml` completes successfully on `main`. Tags and dispatches `release-dev.yml`, unless an auto dev build that is still running or succeeded started in the last `DEV_BUILD_MIN_HOURS` (4).

### Workflow: `release-signed.yml`

Manual `workflow_dispatch`. Requires signing secrets. Builds signed, notarized installers for mac, Windows and Linux in one matrix, then publishes.

Replaced the earlier `release-mac.yml` / `release-win.yml` pair, which raced each other for the same tag and — on the Windows side — uploaded the artifacts *before* signing them.

---

## 9. Environment Variables

| Variable | Default | Purpose |
|----------|---------|---------|
| `ORT_DYLIB_PATH` | unset | Path to `libonnxruntime.{so,dylib,dll}`, ONNX Runtime 1.23 or newer (`ort` is built for API level 23, and 1.23.2 is the version to develop against, see [#383](https://github.com/laadtushar/edytlab/issues/383#issuecomment-6106785529)); a relative path is resolved against the executable's directory, never the working directory. Read by `ml_pipeline::runtime::ensure`, which tries it first, then the directory the installer puts the library in (`Contents/Frameworks` on macOS, Tauri's resource directory on Linux, registered by the app at startup), then next to the executable, and never searches the working directory or the system. Nothing in the app sets it. The release installers carry the pinned library since v0.7.0 ([#383](https://github.com/laadtushar/edytlab/issues/383)), and a build from source has none: to bundle it in a local `tauri build`, fetch it into `apps/desktop/src-tauri/ml-runtime/<platform>` (on Windows also run `python -I scripts/installer-ml-runtime.py stage-vc-runtime apps/desktop/src-tauri/ml-runtime/vc-runtime-x64`) and pass `--config src-tauri/tauri.ml-runtime.<linux\|macos\|windows>.conf.json`, as the release workflows do. Settings shows which library loaded and its version (`ml_runtime_status`), and on macOS older than 13.4 the app refuses to open any library it finds, including one `ORT_DYLIB_PATH` names (a reported version of `10.16`, which is what macOS answers under `SYSTEM_VERSION_COMPAT=1`, is not a real version and does not refuse). On Windows the library's own imports (the VC++ runtime DLLs) are searched for in its directory and `System32` only, never the working directory or `PATH`. `scripts/fetch-ml-runtime.sh linux-x64 ml-runtime/linux-x64` downloads the pinned one, checked against `apps/desktop/src-tauri/ml-runtime.json` (`win-x64` and `osx-universal2` fetch the others), and CI runs `ml-pipeline`'s ignored `cache_smoke`, `runtime_bundle_real` and `onnx_session_builder` tests against it on Linux: `ORT_DYLIB_PATH="$PWD/ml-runtime/linux-x64/libonnxruntime.so" cargo test -p ml-pipeline --test cache_smoke --test runtime_bundle_real --test onnx_session_builder -- --ignored --test-threads=1` |
| `WHISPER_MODEL_PATH` | unset | The speech model's **folder** (`onnx/encoder_model.onnx`, `onnx/decoder_model_merged_int8.onnx`, `tokenizer.json`). `transcribe` uses it instead of the model downloaded in Settings; the ignored `ml-whisper` and `tools` tests need it — see [ML Model Files](#ml-model-files-whisperdemucs) |
| `DIARIZE_MODEL_PATH` | unset | The speaker model's **folder** (`segmentation/model.onnx`, `embedding/model.onnx`, as `crates/ml-pipeline/models.json` pins them). The ignored `ml-diarize` tests need it — see [Running the model tests locally](#running-the-model-tests-locally) |
| `DEMUCS_MODEL_PATH` | unset | The stem model's **folder** (`htdemucs_fwd.onnx` and `htdemucs_fwd.onnx.data`, as `crates/ml-pipeline/models.json` pins them). The ignored `ml-demucs` tests need it — see [ML Model Files](#ml-model-files-whisperdemucs) |

`RUST_LOG` is not listed because nothing reads it (see [Rust Debugging](#rust-debugging)). Skills, agent profiles and the MCP config live under `~/.edytlab/`, which is not configurable.

These are set at runtime; no `.env` file is needed for development.

---

## 10. Common Issues and Fixes

### `error: linker 'cc' not found` (Linux)

Install build-essential:
```bash
sudo apt-get install -y build-essential
```

### `WebView2 not found` (Windows)

The installer handles this automatically via the `embedBootstrapper` mode in `tauri.conf.json`. During development, install WebView2 from [microsoft.com/edge/webview2](https://developer.microsoft.com/microsoft-edge/webview2/).

### `pnpm: command not found` (Windows PowerShell)

```powershell
$env:PATH += ";$env:APPDATA\npm"
```

Add this to your PowerShell profile for persistence.

### Frontend HMR not refreshing after Rust changes

Tauri dev mode recompiles Rust and restarts the shell — the WebView needs a manual refresh in some edge cases. Press `Ctrl+R` in the app window.

### `zoom() throws "No audio loaded"`

See [WaveSurfer Quirks in architecture.md](./architecture.md#wavesurfer-quirks). Guard:
```typescript
if (!wsRef.current || duration === 0) return;
```

### `cargo test` flaking on shared state

With plain `cargo test`, add `-- --test-threads=1` to serialize tests within each binary (CI uses `cargo nextest`, a process per test, so it does not need it): tests that share global state — `crates/ai`'s model-catalogue cache, for one — race otherwise (`cache_returns_within_ttl` flaked on Windows next to a test that calls `clear_cache()`).

### Keychain access dialog on macOS

On macOS, reading a keychain item the running build was not given access to triggers a system dialog, once for each item. edytlab keeps all its secrets in one item (`secrets`) and reads it once per process, so a launch asks at most once; **Always Allow** keeps it from asking again until the next update (the installers are ad-hoc signed, so each update is a new build, #386). In CI, keychain access is pre-authorized.

The first launch of v0.9.2 or later (#734) also reads the per-slot items an earlier build made (`<provider>_api_key`, `<provider>_model`, `active_provider`, …), and macOS asks once for each that exists: that is the last time. It then writes the `secrets` item and `provider-settings.json`, reads both back and deletes the old items. If it cannot (the keychain refused the write, the config folder is read-only, the Secret Service did not answer), the old items stay, are used as before and the migration is tried again at the next launch; the log says why, without a value. To run it again by hand, delete `provider-settings.json` from the app's config folder while the old items are still there; to start over, delete the `secrets` item too.

### Linux: settings gone after a restart, or the "No Secret Service" banner

On Linux edytlab keeps its keys (all in one item, `secrets`) in the **Secret Service** (GNOME Keyring, KWallet or KeePassXC), which survives a reboot. The banner "No Secret Service … is running" means nothing answered on the session D-Bus, so the app fell back to the kernel keyring, and what you save lasts only until the machine restarts (`get_keychain_persistence` reports `persistent: false` and why; the model, base URL, effort and provider are in `provider-settings.json`, a file, so they survive either way and their saves report `persistent: true`). This is common in a bare window manager, a container, an SSH session or a CI box. A Secret Service that goes away *after* launch is not in the banner; the save commands report it instead (each answers `persistent: false` and why for a value that fell back), and Settings shows the same words after the Save that did, then waits for Continue.

To get a persistent store on a machine without a desktop, start a throwaway Secret Service for one session and run the app inside it:

```bash
dbus-run-session -- sh -c 'echo -n dev | XDG_DATA_HOME="$(mktemp -d)" gnome-keyring-daemon --unlock --components=secrets; pnpm --filter @edytlab/desktop tauri dev'
```

The `XDG_DATA_HOME` on the daemon matters: `gnome-keyring-daemon --unlock` writes `$XDG_DATA_HOME/keyrings/login.keyring`, so without it the daemon works in your real `~/.local/share/keyrings` and can create a `login.keyring` there that outlives the session. With it, the keyring lives in a temporary directory and goes when you delete that. (It is set for the daemon only, so the app keeps its usual data directory.) For a permanent store, run GNOME Keyring, KWallet or KeePassXC with its Secret Service integration turned on in your normal session. (A KeePassXC with no database exposed does not work: both reading and saving fail.)

If the banner is "Couldn't read your saved settings from the system keychain", the Secret Service is there but locked or the unlock prompt was dismissed: unlock it and restart edytlab. Until then the keychain is not asked again, so no agent is built (a chat message says "no agent configured: the keychain refused access at launch …"); pressing Save in Settings tries again, and a save that goes through builds it.

The real-keychain tests in `crates/ai/tests/keychain_secret_service.rs` are `#[ignore]`: they write to the keychain of whoever runs them, and CI has no Secret Service. Run them inside the same kind of session, with its own `XDG_DATA_HOME`:

```bash
dbus-run-session -- sh -c 'echo -n dev | XDG_DATA_HOME="$(mktemp -d)" gnome-keyring-daemon --unlock --components=secrets; cargo test -p ai --test keychain_secret_service -- --ignored'
```

What CI does pin, with no Secret Service: the store logic and the migration against fake slots that count every call (`crates/ai/src/keychain/os.rs` and `keychain/layout_tests.rs`), and `the_linux_default_store_is_the_secret_service_not_the_kernel_keyring`, which fails if the `keyring` features in `crates/ai/Cargo.toml` stop selecting the Secret Service.

### `cannot find crate for X`

Run `cargo build --workspace` first to ensure all crate artifacts are built. If a workspace member is missing from `Cargo.toml [workspace.members]`, add it.

### TypeScript errors after adding a Tauri command

Ensure the return type in `commands/` matches the TypeScript interface in `tauri-bridge.ts`. Rust `u64` maps to TypeScript `number`, `String` maps to `string`, `Option<T>` maps to `T | null`.

---

## 11. Acceptance Gate

Run this before opening any PR. CI runs the same checks (its Rust tests through `cargo nextest`, see section 8).

```bash
# 1. Format check
cargo fmt --all -- --check

# 2. Lint (zero warnings allowed)
cargo clippy --workspace --all-targets -- -D warnings

# 3. Rust tests (as CI: a process per test; nextest skips doctests)
cargo nextest run --workspace --profile ci
cargo test --workspace --doc

# 4. Frontend tests
pnpm --filter @edytlab/desktop test

# 5. Frontend tests with React's scheduler 40 ms late (#349)
pnpm --filter @edytlab/desktop test:slow-scheduler

# 6. TypeScript check (tsc -b: app, tests, vite.config.ts)
pnpm --filter @edytlab/desktop typecheck

# 7–8. The frontend in Chromium — for anything that changes what mounts, draws, scrolls or decodes
pnpm --filter @edytlab/desktop typecheck:e2e
pnpm --filter @edytlab/desktop test:e2e
```

All eight must pass. CI blocks merge on any failure.

---

*Kept current by the staleness sweep in `CLAUDE.md`; it describes `main`, not a release.*
