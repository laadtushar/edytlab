# edytlab

[![Latest release](https://img.shields.io/github/v/release/laadtushar/edytlab)](https://github.com/laadtushar/edytlab/releases/latest)
[![License: MIT](https://img.shields.io/github/license/laadtushar/edytlab)](LICENSE)
[![Platforms: macOS | Windows | Linux](https://img.shields.io/badge/platforms-macOS%20%7C%20Windows%20%7C%20Linux-informational)](https://github.com/laadtushar/edytlab/releases/latest)
[![Website: edytlab.com](https://img.shields.io/badge/website-edytlab.com-9D4EF5)](https://edytlab.com)

**Talk to Claude. Get pro-grade audio edits.**

A Tauri 2 desktop audio editor where producers, podcasters, and DJs edit audio by chatting with an AI agent. Load two tracks, ask it to bring one to the other's tempo and blend them with a crossfade, and export a WAV. Refine the result through conversation, with an audible A/B at each step.

**What it does not do yet.** Stem separation and transcription run on this computer, each once you download its model in Settings → Account: the speech model from v0.8.0 ([#383](https://github.com/laadtushar/edytlab/issues/383), [#384](https://github.com/laadtushar/edytlab/issues/384)), the stem model from v0.9.4 ([#385](https://github.com/laadtushar/edytlab/issues/385)); stems are estimates, not studio-clean isolations. It edits files: no MIDI, no instruments, no plugin hosting. The installers are unsigned ([#386](https://github.com/laadtushar/edytlab/issues/386)).

Local-first, multi-provider, pure-Rust DSP. Builds for macOS (universal), Windows and Linux.

## Install

Download the installer for your system from the [latest release](https://github.com/laadtushar/edytlab/releases/latest): a universal `.dmg` for macOS, an `.msi` or NSIS `.exe` for Windows, a `.deb` or AppImage for Linux. The installers are **unsigned** ([#386](https://github.com/laadtushar/edytlab/issues/386)), so macOS and Windows warn on first launch; the site's [getting-started guide](https://edytlab.com/docs/getting-started) walks through it. Then add a provider key (or sign in with a ChatGPT plan, or point it at Ollama) in Settings and drop in a WAV, MP3, FLAC, Ogg Vorbis, Opus, AIFF or Apple Lossless (ALAC) M4A file, or an AAC M4A on macOS and Windows. To build it yourself, see [Quick start](#quick-start).

## Website and docs

- Website: <https://edytlab.com> (source in `/website`)
- Design spec: [`docs/specs/2026-05-05-conversational-audio-editor-design.md`](docs/specs/2026-05-05-conversational-audio-editor-design.md)
- Documentation index: [`docs/README.md`](docs/README.md)

## Key features

- **Conversational multi-track production.** Say *"match Neon Rush to Midnight Drive's tempo, start it 8 bars before Midnight Drive ends, crossfade with a low-pass on the outgoing track, then master to −14 LUFS and export a WAV"* and the agent plans, executes, and renders. Every edit is a node you can branch from and A/B in the canvas.
- **Pure-Rust DSP.** Decode (`symphonia`), resampling (`rubato`), and effects written in-house in `crates/audio-dsp` — a crate with deliberately zero dependencies. DSP quality is non-negotiable and there is no Python in the hot path.
- **Local-first.** Audio never leaves your machine unless you export. The agent talks to the LLM you pick — a hosted one, or a local model through Ollama; the audio engine runs entirely in-process.
- **Multi-provider LLMs out of the box.** Six API providers plus your ChatGPT plan: Anthropic, OpenRouter, OpenAI, Groq, Gemini and Ollama — each hosted provider with its own key in the OS keychain (Ollama needs none) — and, as a preview, Continue with ChatGPT to use a ChatGPT Plus or Pro plan's usage instead of a key. Switchable from the Settings panel without reinstall. Adding another is a single `LlmProvider` impl.
- **Punch in with the rest of the mix playing.** Select a region, press Punch, and hear the mix (the track you are replacing is silent inside the region) while you re-record it; the take is placed with the delay measured for your speakers and microphone, or typed by hand, and refused without one, so it does not land late. One history step, Cancel leaves none ([#203](https://github.com/laadtushar/edytlab/issues/203)).
- **A real mixing surface.** Tracks, clips, buses and sends, effect chains on a track, a bus or the master (gain, limiter, low-pass, high-pass and notch run in the streaming renderer), markers, volume envelopes and per-track gain, pan, mute and solo. The agent and your hands edit the same session, and recording a take or a punch-in lands on the timeline like any other clip. The effects a render cannot run yet are named in a banner, never dropped silently.
- **Skills, memory and agent profiles.** Twelve bundled skills (podcast cleanup, loudness mastering, ACX audiobook checks, a vocal chain and more) are templates the agent follows when your request matches; you can add your own. Global and per-project markdown memory goes into the system prompt, and a saved profile fixes a model, a tool whitelist and a prompt.
- **Branchable session graph.** Every state is a node in a DAG. Fork, name, compare, revert — A/B is first-class, not an undo stack. The Graph view draws the DAG next to the timeline.
- **Transcription and stem separation work once their models are downloaded** (the speech model from v0.8.0, the stem model from v0.9.4). `transcribe` runs Whisper (base, about 139 MB, pinned by commit and SHA-256) on the CPU of this computer, on the ONNX Runtime library the installers carry (1.23.2, since v0.7.0). The model is downloaded from Hugging Face (v0.8.0 and later), but only when you click Download in Settings → Account: nothing downloads by itself, and the tool never fetches it; without it `transcribe` says so and the chat shows a card that sends you to Settings ([#383](https://github.com/laadtushar/edytlab/issues/383), [#384](https://github.com/laadtushar/edytlab/issues/384)). Your audio never leaves the computer; the words it finds reach your AI provider like any tool result. The transcript drives `cut_words`, `remove_fillers`, `select_region`'s `text` mode and the Transcript tab, and a transcript records the track it was made from so an edit by words cuts that track. `duck_under_speech` and `select_region`'s `speech_passage` need no transcript: they key on a voice track's audio (`voice_tracks`), the voiced sound rather than level. Demucs (stem separation) runs HT-Demucs v4 on the same ONNX Runtime: `separate_stems` splits a track or a file into four stem WAVs on this computer ([#385](https://github.com/laadtushar/edytlab/issues/385)). It needs the stem model (about 171 MB, pinned in `models.json`), which you download from Hugging Face with the Stem model row in Settings → Account, only when you click Download (a developer can point `DEMUCS_MODEL_PATH` at a folder holding it instead); without it the tool says so and the agent tells you.
- **Time and pitch without a C dependency.** Time-stretch, pitch-shift, formant preservation and beat-grid warping run on a phase vocoder written here, on `realfft`. Rubber Band was the original plan and was dropped: it needs a different native package on each of the three CI targets, and a native dependency is the kind of thing that breaks every build at once. See the module docs in `crates/audio-time/src/vocoder.rs` for the trade that buys and what it costs.

## Demo videos

Screen recordings of the desktop app with Claude as the agent, each one a DJ job: three end in an exported file, and the fourth is a whole transition asked for in one sentence. They also play on the website: <https://edytlab.com/#demos>.

All four are recorded with sound: waits for Claude are sped up, and every playback is in real time. They run 3:45, 2:38, 2:34 and 1:12.

- [**Beatmatch and blend two tracks**](website/public/demos/dj-beatmatched-transition.mp4): the DJ asks what they are working with; Neon Rush is time-stretched to Midnight Drive's tempo, keeping its pitch, and started under Midnight Drive's last 8 bars. Midnight Drive fades out under a low-pass filter while Neon Rush fades in; the mix is mastered for streaming and exported as a WAV.
- [**Extend an intro for mixing**](website/public/demos/dj-extended-club-intro.mp4): the DJ asks for Solar Flare's tempo and bar length; the drums-only first 8 bars are copied and pasted after themselves, so the intro runs 16 bars; a high-pass filter holds the low end back until the drop, the first 4 bars fade in, and the track is exported as a WAV. You hear the new intro, then the drop.
- [**A three-track mini-mix**](website/public/demos/dj-mini-mix.mp4): three tracks are brought to one tempo, sequenced with overlaps of about 4 bars and crossfades, asked to bring each to about −14 LUFS and to put a limiter on the master, then exported as a WAV.
- [**One sentence, one transition**](website/public/demos/dj-one-prompt-transition.mp4): one request stretches Neon Rush to Midnight Drive's tempo, keeping its pitch, starts it at 16 seconds, fades Midnight Drive out and Neon Rush in over the next 16 seconds and low-passes Midnight Drive until it ends; then the transition plays.

The list lives in [`website/lib/demos.ts`](website/lib/demos.ts); its test fails if a listed video or poster is missing from `website/public/demos/`.

## Quick start

Prerequisites:

- Rust toolchain pinned by `rust-toolchain.toml` (currently 1.94, installs automatically via `rustup`)
- Node 22.22.2+ (CI uses 24) and `pnpm` 10.34.9 (the `packageManager` pin; Corepack or `pnpm` 10 self-manage it)
- Platform Tauri prerequisites: see <https://tauri.app/start/prerequisites/> (Xcode CLT on macOS, MSVC build tools + WebView2 on Windows, the WebKitGTK / GTK / ALSA dev packages on Linux — the exact `apt` list is in [`docs/development-guide.md`](docs/development-guide.md#linux-ubuntu-2204))

```bash
git clone https://github.com/laadtushar/edytlab.git
cd edytlab
pnpm install
pnpm tauri:dev          # equivalent to: pnpm --filter @edytlab/desktop tauri dev
```

The first build is slow — `cargo` compiles the full Rust workspace plus Tauri. Subsequent runs are incremental.

## AI provider setup

edytlab supports six API providers plus your ChatGPT plan out of the box. Each hosted API provider has its own API key in the OS keychain (Ollama needs no key), and you can switch the active provider from the gear icon in the app header without restarting.

| Provider | Get a key |
|---|---|
| Anthropic | <https://console.anthropic.com/settings/keys> |
| OpenRouter | <https://openrouter.ai/keys> |
| OpenAI | <https://platform.openai.com/api-keys> |
| Groq | <https://console.groq.com/keys> |
| Gemini | <https://aistudio.google.com/apikey> |
| Ollama | none — runs locally, point it at your own daemon |
| ChatGPT plan | no key — Settings → Account → **Continue with ChatGPT** signs you in through your browser (see below) |

### Your ChatGPT plan (preview)

Instead of an API key, edytlab can run the assistant on a ChatGPT plan through OpenAI's [Sign in with ChatGPT](https://developers.openai.com/siwc/token-sharing-open-source) for open-source apps, which OpenAI describes as a preview. Eligible requests then count toward the usage included in the plan, and you set a weekly limit for edytlab in ChatGPT under Settings → Usage. Available for ChatGPT Plus and Pro. It may not be available on workspace plans; that depends on OpenAI and your admin. In Settings → Account choose **ChatGPT plan** and **Continue with ChatGPT**; edytlab opens your browser, and you sign in on OpenAI's page. edytlab keeps only a refresh token, in the OS keychain with the API keys (the `chatgpt_refresh_token` entry of the one `secrets` item), and a small `registration.json` (a host ID, the client ID OpenAI issued, the account's identifier and its email as a label) in its config folder. The audio never leaves the computer, as with every provider. Signing out asks OpenAI to revoke the refresh token (and says so if that could not be confirmed), but it does not disconnect edytlab in ChatGPT: do that under ChatGPT settings, Security and login, Sign in with ChatGPT. Details: [privacy](https://edytlab.com/privacy) and the [ChatGPT plan section of the user guide](https://edytlab.com/docs/user-guide/chatgpt-plan). The design is in [`docs/specs/2026-10-10-chatgpt-subscription-sign-in.md`](docs/specs/2026-10-10-chatgpt-subscription-sign-in.md).

Keys are stored via the [`keyring`](https://crates.io/crates/keyring) crate — Keychain on macOS, Credential Manager on Windows, and on Linux the Secret Service (GNOME Keyring, KWallet or KeePassXC, through the crate's `sync-secret-service` feature, encrypted on the bus with `crypto-rust`), so they survive a reboot. With no Secret Service running they fall back to the kernel keyring (`keyutils`) for that boot only, and the app shows a banner saying so; a Save that falls back after launch (the service went away) says so too, in Settings, and holds the dialog open until you go on. Values that earlier builds left in the kernel keyring are moved into the Secret Service on first read. All the secrets are in **one** keychain item (service `app.edytlab.desktop`, account `secrets`), a JSON object from slot name to value: `<provider_id>_api_key` for each hosted provider and `chatgpt_refresh_token`. It is read once per process and kept in memory, so macOS asks for your login password at most once per launch instead of once per setting, and a change to a model, a base URL, a reasoning effort or the active provider touches the keychain not at all. Those settings are not secrets: they are in `provider-settings.json` in the app's config folder (`<provider_id>_model`, `<provider_id>_base_url` and `<provider_id>_effort` per provider, and `active_provider`), written by replacing the whole file. Builds before v0.9.2 kept every value as an item of its own (`anthropic_api_key`, `openai_model`, …); the first launch of a build with this layout reads them once, writes the new item and the file, reads both back, and only then deletes the old items. If any step fails the old items stay and are used as before, and the next launch tries again (#734, [ADR 0009](docs/adr/0009-settings-and-secrets-storage.md)).

The model picker is a combo (free-form input + curated suggestions from the live catalogue) so a brand-new model id works the moment you know it.

Ollama is sent a smaller set of tools than the hosted providers: the common edits plus any tool your message names, with shortened descriptions, so a first request fits a small local context (see [Request size and small-context models](docs/architecture.md#request-size-and-small-context-models)). A tool that is not offered still runs if the model calls it.

## Use edytlab from another agent (MCP server)

*From v0.10.0.*

`edytlab-mcp` serves edytlab's audio tools over stdio MCP, so Claude Code, Claude Desktop or Cursor can edit a project without the app's own assistant. One process serves one project, named with `--project`. It makes no network request and needs no API key: audio stays on your computer, and the host you connect it to decides what its model sees of the results.

| `--mode` | What the host's agent can do |
|---|---|
| `read` | Inspect only: list the session, measure, analyse, preview. Works while the app has the project open, and sees the app's last saved state. |
| `edit` (default) | Also make edits that stay inside the project. Each is a node in the session graph, so you can undo it in the app. |
| `full` | Also export files and rewrite history (`render_final`, the exports, `compact_session`, `revert_to`). Exports go only to the project's `exports/` folder or an `--export-dir` you name. |

`--import-dir <folder>` lets `load` and the analysis tools read audio from one more folder (the default is the project only); `--export-dir <folder>` adds a place `full` may write. Both repeat. `edit` and `full` hold the project's lock, so they are refused while the app has that project open (the message names it); close the project there, or use `--mode read`. After a server edit, reopen the project in the app to see it. Only app versions from v0.10.0 take the lock, so close older windows first.

```bash
# Claude Code: edit mode (the default), one project
claude mcp add edytlab -- edytlab-mcp --project ~/Music/my-project
# read-only
claude mcp add edytlab-read -- edytlab-mcp --project ~/Music/my-project --mode read
```

The same command, arguments and `--mode` go in the `mcpServers` entry of Claude Desktop's `claude_desktop_config.json` or Cursor's `mcp.json`. Your host's own approval prompt still applies on top of the mode. The server also offers the project's tracks, buses, markers and history as resources, and the skills in `~/.edytlab/skills/` as prompts (they appear as slash commands in Claude Code once the app has run).

**Getting the binary.** It ships with the app and as a standalone release asset from v0.10.0; the installers put it next to the app: `/Applications/edytlab.app/Contents/MacOS/edytlab-mcp` on macOS, `/usr/bin/edytlab-mcp` from the Linux `.deb`, and beside `edytlab-desktop.exe` on Windows (`%LOCALAPPDATA%\edytlab\` for the setup `.exe`, `C:\Program Files\edytlab\` for the `.msi`). The AppImage keeps it inside the image, so on Linux use the `.deb` or the `edytlab-mcp-<version>-<platform>` archive attached to each release. Give `claude mcp add` the full path if it is not on your `PATH`. To build it from source:

```bash
cargo run -p mcp-server --bin edytlab-mcp -- --project <dir> --mode read
# or build once and point the host at target/release/edytlab-mcp
cargo build --release -p mcp-server
```

Design and rules: [ADR 0010](docs/adr/0010-mcp-server-mode.md) and [`docs/agents/mcp-server.md`](docs/agents/mcp-server.md).

## Architecture

```
┌──────────────────────────────────────────────────────────────────┐
│  Tauri shell (React 19 + Vite + Tailwind)                        │
│   Canvas (waveform)  ·  Chat panel  ·  Graph view  ·  Settings   │
└──────────────────────────────────────────────────────────────────┘
                       │ tauri::command + Tauri events
┌──────────────────────────────────────────────────────────────────┐
│  Rust core (cargo workspace)                                     │
│   crates/ai          — LlmProvider trait, agent loop, keychain   │
│   crates/app-core    — app state and logic behind the commands   │
│   crates/tools       — 115 deterministic tools + dispatcher      │
│   crates/session     — DAG of session states, fork/diff/compare  │
│   crates/audio-*     — decode, DSP, engine, time-domain ops      │
│   crates/ml-*        — Whisper, diarize, Demucs (run on ONNX)    │
│   crates/mcp-server  — edytlab-mcp: tools over stdio MCP         │
│   crates/web-server  — edytlab-server: commands over HTTP (SaaS) │
└──────────────────────────────────────────────────────────────────┘
                       │
┌──────────────────────────────────────────────────────────────────┐
│  LLM providers (pluggable at runtime)                            │
│   Anthropic · OpenRouter · OpenAI · Groq · Gemini · Ollama       │
│   (six API providers plus your ChatGPT plan)                     │
└──────────────────────────────────────────────────────────────────┘
```

In the window, every call to the backend (commands, events, file URLs, dialogs, file drops) goes through one `Transport` (`apps/desktop/src/lib/transport`), whose Tauri implementation is the only code that imports `@tauri-apps`; a hosted build would supply another ([`docs/saas-evaluation.md`](docs/saas-evaluation.md)).

Single user turn: chat message → `crates/ai` agent loop (reading the provider's SSE stream) → tool calls dispatched in `crates/tools` → DSP in the audio engine → Tauri events (`agent://…`, emitted from `crates/app-core/src/events.rs`) stream back to the chat and timeline. The `LlmProvider` trait in `crates/ai/src/provider.rs` owns auth, endpoint path, request serialization, and stream parsing — that's the extension point for new providers.

For the long version, read [`docs/specs/2026-05-05-conversational-audio-editor-design.md`](docs/specs/2026-05-05-conversational-audio-editor-design.md) §5.

## Tech stack

- **Shell:** Tauri 2, Rust workspace (edition 2021, toolchain 1.94), `cargo` profile-release with `lto = true`
- **Frontend:** React 19, Vite 7, Tailwind 4, `@xyflow/react` for the graph view, `wavesurfer.js` for waveforms
- **Audio:** `cpal` (microphone capture), `symphonia` (decode), `rubato` (resampling), `realfft` (spectral), `hound` (WAV), `flac-codec` and `rusty_mp3` (export), plus in-house effects in `crates/audio-dsp`
- **ML:** `ort` (ONNX Runtime, `load-dynamic`) for Demucs / Whisper — the installers carry the runtime library (1.23.2, since v0.7.0), and `ml-whisper` runs Whisper on a model the user downloads (`transcribe`), and the stem model (`ml-demucs`, run by `separate_stems`) is downloaded the same way, from its row in Settings, but no model is bundled ([#383](https://github.com/laadtushar/edytlab/issues/383))
- **LLM:** `reqwest` + `eventsource-stream` for SSE; `keyring` for OS-keychain credential storage
- **Test:** `cargo test` (unit + integration), `vitest` (frontend), Playwright (`apps/desktop/e2e/`, the frontend in Chromium with the IPC boundary faked), `wiremock` for HTTP fakes
- **Tooling:** pnpm 10 workspace, conventional commits

## Project structure

```
apps/
  desktop/            Tauri shell — React frontend (src/) + Rust bridge (src-tauri/)
  cli/                Headless one-turn agent driver (edytlab-cli) for E2E tests and smoke runs
crates/
  ai/                 LLM provider abstraction, agent loop, keychain, prompt cache
  app-core/           Application state and the logic behind the commands, with no Tauri in it (ADR 0012); the desktop re-exports it
  tools/              115 audio-editing tools (load, cut, gain, normalize, render, …)
  session/            Session-graph data model, DAG storage, fork/diff/compare
  audio-decoder/      File decode (symphonia)
  audio-dsp/          Sample-level DSP shared by the tools and the renderer (no dependencies)
  audio-engine/       DSP graph + render
  audio-time/         Time-stretch and pitch-shift primitives
  audio-analysis/     BPM, key, beat-grid, transients
  recorder/           Microphone capture to WAV; recording-latency measurement; the punch-in's monitor and take (cpal)
  memory/             Global and per-project markdown memory for the system prompt
  skills/             User skill library, appended to the prompt when a skill matches
  agent_profiles/     Saved model + tool-whitelist + prompt profiles
  mcp/                MCP server config, lifecycle and JSON-RPC (edytlab as an MCP client)
  mcp-server/         `edytlab-mcp`: serves the tools over stdio MCP for one project, in `read`, `edit` or `full` mode (ADR 0010)
  web-server/         `edytlab-server`: the command registry over HTTP for the hosted version, behind sign-in (ADR 0013; in progress: email-link sign-in through Supabase, not open to the public yet)
  ml-demucs/          Stem separation: HT-Demucs v4 on ONNX Runtime (#385)
  ml-diarize/         Speaker diarization (pyannote-style pipeline on ONNX; the `diarize` tool runs it on the speaker model the user downloads in Settings, #168)
  ml-whisper/         Transcription (run by the `transcribe` tool on the model the user downloaded, #384)
  ml-pipeline/        Shared ONNX runtime gate, verified model downloader + the user-started speech-model download (#383) + inference cache
docs/                 Specs, handover, packaging notes
.github/workflows/    CI, cargo and pnpm audit, auto-release, unsigned dev/release and signed release pipelines
tests/                Shared fixture notes and golden-data placeholders
```

## Development

The full acceptance gate (mirrors `CLAUDE.md`) — run before opening a PR:

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
pnpm --filter @edytlab/desktop test
pnpm --filter @edytlab/desktop test:slow-scheduler   # same suite, React's scheduler 40 ms late
pnpm --filter @edytlab/desktop typecheck      # tsc -b: app, tests and vite.config.ts
pnpm --filter @edytlab/desktop typecheck:e2e
pnpm --filter @edytlab/desktop test:e2e       # Playwright in Chromium; needs `playwright install chromium` once
```

Common one-shots:

```bash
pnpm tauri:dev                                       # run the desktop app in dev mode
pnpm --filter @edytlab/desktop test:watch            # vitest in watch mode
cargo test -p ai                                     # test a single crate
cargo run -p edytlab-cli -- --message "<text>"       # one agent turn, headless (key from ANTHROPIC_API_KEY)
```

The Tauri bundle build is intentionally **not** in CI (too slow); release workflows cover that path.

## Releases

- **Auto dev releases.** `auto-release.yml` listens to `ci.yml`'s `workflow_run` on `main`. On green, it tags `v<version>-dev.<run_number>` and dispatches `release-dev.yml`, which builds **unsigned** bundles — a universal macOS `.dmg`, Windows `.msi` + NSIS `.exe`, Linux `.deb` + AppImage — and attaches them to a GitHub Release. On a green matrix the `publish` job flips that release out of draft, so a green push to `main` publishes a dev prerelease, at most one every 4 hours (a green main run inside that window tags nothing, and a newer auto dev build cancels an older one still running, which deletes its own draft); it is marked `prerelease` with `make_latest=false`, so it never takes the Latest badge from a real release. A draft is what a *failed* matrix leaves behind.
- **The ONNX Runtime in every installer.** Each release leg fetches the pinned ONNX Runtime (`apps/desktop/src-tauri/ml-runtime.json`), builds with its platform's `tauri.ml-runtime.<os>.conf.json` overlay, and checks every installer before uploading it (`scripts/installer-ml-runtime.py`): the library and its notices are where the app looks, and the app binary from that installer reports it bundled (`--ml-runtime-status`). `release-dev.yml` dispatched with `dry_run: true` builds and checks without releasing anything.
- **Versioned releases (unsigned for now).** `release-dev.yml` dispatched with `channel: release` publishes a real release — not a prerelease, marked Latest. Every release from v0.2.0 on has shipped this way.
- **Signed releases.** `release-signed.yml` builds all three platforms in one matrix — Apple notarization on mac, Authenticode + DigiCert timestamp on Windows, unsigned `.deb`/AppImage on Linux. **Manual** `workflow_dispatch`, gated on signing secrets being provisioned. They are not provisioned yet, so every release so far is unsigned ([#386](https://github.com/laadtushar/edytlab/issues/386)). It builds first and uploads only after signing, so the published assets are always the signed bytes. See [`docs/packaging-windows.md`](docs/packaging-windows.md) for the Windows side, including the SmartScreen reputation note.
- Bundle targets are pinned in `tauri.conf.json` to `["app", "dmg", "msi", "nsis", "deb", "appimage"]` — don't revert to `"all"`.

App version is canonical in `apps/desktop/src-tauri/tauri.conf.json`; the `package.json` files and the Cargo workspace's `[workspace.package] version` mirror it, and `apps/desktop/src/__tests__/appVersion.test.ts` fails if they drift.

## Contributing

Working-style rules, branch naming, conventional-commit prefixes, and acceptance gates are codified in [`CLAUDE.md`](CLAUDE.md). One concern per PR; open as draft, squash-merge once CI is green. The contributor guide is [`docs/contributing.md`](docs/contributing.md) (how to add a tool, provider or component, test requirements); there is no separate CONTRIBUTING file.

## Roadmap

The spec's three phases (single-track edit, mashup, conversational mix engineer; spec §9) have all shipped features in the v0.x releases; v1.0 is not tagged yet. What each release changed is on the [changelog](https://edytlab.com/changelog).

Out-of-scope for v1, on the post-v1 roadmap:

- **v2 — backlog.** Real-time DJ performance mode (live decks, controllers, beat-jump). Note-level / RipX-style harmonic editing. VST3 / CLAP plugin hosting. DAW round-trip (OMF / AAF / Logic project export).
- **Deferred.** ASIO support on Windows. Mobile companion. Multi-user collaboration. Cloud project sync.
- **Out.** Music *generation* (Suno / Udio territory) — edytlab edits and mixes existing audio.

## Configuration

- **API keys:** stored in the OS keychain via the `keyring` crate, all in one item (`secrets`, a JSON map with a `<provider>_api_key` entry per provider). Never committed; never logged. The ChatGPT plan has no key: its sign-in's refresh token is the `chatgpt_refresh_token` entry of the same item, and its non-secret registration is `chatgpt/registration.json` in the app config folder.
- **Active provider + model:** stored in `provider-settings.json` in the app config folder (`active_provider`, and per provider `model`, plus `base_url` and `effort` when set; no secret is ever in it) and mirrored in `localStorage` (`edytlab.provider`, `edytlab.model.<provider>`).
- **Rust toolchain:** pinned via `rust-toolchain.toml`. CI uses the same pin.
- **Tauri config:** `apps/desktop/src-tauri/tauri.conf.json` — bundle targets, identifier, signing entitlements, WebView2 install mode.

## License

MIT — see [`LICENSE`](LICENSE). The libraries, fonts and code edytlab is built from have licences of their own; their texts and copyright notices are in [`THIRD_PARTY_NOTICES.txt`](apps/desktop/src-tauri/licenses/THIRD_PARTY_NOTICES.txt), which every installer carries and the app shows under Settings → Account → Open source licences.
