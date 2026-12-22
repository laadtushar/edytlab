---
title: "0013. A web server hosts the app core for browser clients"
sidebarTitle: "0013 Web server"
---

Status: Accepted, 2026-12-20 (proposed and accepted by the owner the same day). Phase 3 of `docs/saas-evaluation.md` §8, for #389. Nothing here is
built, and the owner has not decided anything marked **Owner**. It assumes
`0012`, which is on the unmerged branch `claude/feature/app-core-crate`
(3e9d4b4f when this was written), and a phase 1 that does not exist yet: the command bodies in
`app-core` and a `Host` trait.

## Context

The frontend reaches its backend through one interface, `Transport` (`lib/transport/index.ts`,
#1101). The desktop implements it over Tauri. A browser needs a second implementation and a server
that answers it. What the server would call:

- **109 Tauri commands** (`git grep '#\[tauri::command'` in `apps/desktop/src-tauri/src`, all
  registered in the `generate_handler!` in `lib.rs`), in 18 files of `commands/`. Every one returns
  `CmdResult<T>`, that is `Result<T, String>`.
- **115 agent tools** (`docs/tools-reference.md`).
- **13 event names** the Rust side emits, from 16 `.emit(` calls: the eight `agent://*` events,
  `marker-changed`, `tool-progress`, `ml-model-progress`, `chatgpt://status` and the native
  menu's `menu://open-file`.
- **Two non-Tauri hosts of the tools already exist**: `edytlab-cli` and `edytlab-mcp`
  (`crates/mcp-server`, 0010). The MCP server is the closest model: it confines every path
  argument in one place (`paths.rs`, with `Roots`), serves a tier of the tools chosen by name
  (`tier.rs`: `READ` 13, `EDIT` 93, `FULL` 6, so 112 of the 115), and checks both tables against the
  registry in a test (`tests/tiers.rs`). It runs no agent and has no HTTP stack, so it is a model
  for the policy, not a base for the server.

What the code makes hard (each fact is checked in the section that needs it):

- **Clip paths are absolute and part of a node's identity** (`crates/session/src/relocate.rs`: the
  node id hashes the state, paths included). A project cannot move to another path without
  rebinding, and `relocate` rebinds only files in the three hash-named store folders.
- **Several things are process-wide**: `tools::progress` (one sink, one cancel flag),
  `ai::keychain` (`SETTINGS_DIR` and the secrets `STORE`, both `OnceLock`), and
  `tools::render::RENDERS`, the permit of 0011.
- **The ChatGPT sign-in listens on a loopback port** on the machine it runs on, which on a server
  is not the user's machine.

This record decides the server's shape. It does not decide hosting, keys, pricing or the name; those
are in "Open questions for the owner".

## Decision

A crate `crates/web-server` (library `web_server`, binary `edytlab-server`, like `mcp-server`)
on `axum` and `tokio` calls `app-core`'s command bodies. The browser build of the frontend gets an
`HttpTransport` (`lib/transport/http.ts`). Sections 1 to 8 are the decisions; 9 is the order of
work.

### 1. Process model

**A workspace is one `AppState`** (renamed `Workspace` by phase 1) **plus what a server adds**: the
user's `Host`, the roots its paths may land in, an event ring, a last-activity time and the
subscribers. The registry, `WorkspaceRegistry`, maps `(user_id, project_id)` to an
`Arc<Workspace>`. A tab is a subscriber, not a workspace: a second tab of the same user on the same
project attaches to the same workspace. This is what the desktop already is (one `AppState` with one
open project), and `session::live` already lets a window and a running turn share one `LiveStore`
per folder (#501).

**Limits, v1.** One live workspace per user (`max_workspaces_per_user = 1`): opening another
refuses with 409 while a turn, a render or an ML job runs in the first, and evicts it otherwise.
The key is already `(user, project)` so the limit can rise without a change of shape.

**Lifetime.** Created by `open_project` (which on the web names a project the user owns, §4).
Evicted when it has had no subscriber and no work for `IDLE_TTL` (starting value 15 minutes, a
setting), or oldest-idle-first when the process is short of memory. Never evicted while *busy*: a
turn holds the agent lock (`send_message` returns when the turn ends), a plan card parks a turn up
to `ANSWER_TIMEOUT` (300 s, `crates/ai/src/approval.rs`), and a render or ML job holds a permit.
Eviction loses no project data, because the store writes the node first and `head` second (0006,
saas-eval §4) and every edit is a node; it drops the in-memory `AppState`, the agent and the plan
gate, releases the `LiveStore`, and sends `workspace://evicted`. To check in PR 3: whether the
agent's conversation history is kept anywhere but the `Agent`; if not, eviction ends the chat as
closing the window does.

**Workspaces per process, v1: one.** The reason is two process-wide things that two users cannot
share, the progress sink with its cancel flag and the keychain's directory and store (first two rows
below). PR 2 of §9 fixes them, and it is the gate for raising `max_workspaces_per_process`. Until then a deployment scales by running more processes. With one
workspace per process, 0011's `MAX_CONCURRENT_RENDERS = 1` means one render per user, which is what it
means on the desktop. Nothing in this record changes 0011's limit.

| Process-wide today | Where | Shared by two workspaces? | Decision |
|---|---|---|---|
| progress sink (first call wins) and cancel flag | `crates/tools/src/progress.rs` | No: one user's cancel stops another's tool, and events go to the first sink | Per workspace (saas-eval §4(b)), PR 2 |
| keychain settings dir and secrets store | `crates/ai/src/keychain.rs` (`SETTINGS_DIR`, `STORE`) | No | Reach secrets only through the `Keychain` seam of 0005 and the new `SecretStore` (§3); the server never calls the `ai::keychain` functions (a `git grep` test), PR 2 |
| render permit | `crates/tools/src/render.rs` (`RENDERS`) | Yes, by design: it is the process's CPU and memory budget | Keep at 1 (0011). Raising it needs the app-level measurement 0011 names |
| loaded Whisper model, one slot | `crates/tools/src/tool/transcribe.rs` (`LOADED`) | Yes: the model is pinned and immutable | Keep; a gain, not a leak |
| model-list cache | `crates/ai/src/models.rs` (`CACHE`) | Yes: keyed by provider, endpoint and a hash of the key | Keep |
| preview-cache holds | `crates/tools/src/preview_cache.rs` (`HELD`) | Yes: keyed by path, and paths are per user | Keep |
| live-store registry | `crates/session/src/live.rs` | Yes: keyed by folder identity | Keep; it is also the second-process backstop (§4) |
| ChatGPT refresh locks | `crates/ai/src/chatgpt/session.rs` | Yes: keyed by directory | Moot: the plan is not offered (§8) |

**Memory.** The numbers that exist, from `docs/saas-evaluation.md` "Phase 0 results",
`docs/specs/render-concurrency-721.md` and `docs/agents/ml-models.md`:

- A render of the 200-track approximation peaks at about 171 MiB for one, 339 MiB for two and 675 MiB
  for four at once, and four ran no faster than one. A typical edit costs about one CPU second per
  minute of audio, and a big multitrack render about 11.8 s per minute.
- One stem separation peaks at 2.7 GB (102 s of audio) to 3.0 GB (306 s), and ML needs about 4 GB
  free to start.
- An idle workspace (a `Workspace` with a new project open, an agent and the dispatcher) costs
  **0.63 MiB** of resident memory beyond the first, which costs 8.2 MiB with the process's one-time
  statics (`crates/app-core/tests/idle_workspace_probe.rs`, [ML run 50908941727](https://github.com/laadtushar/edytlab/actions/runs/50908941727), 4 vCPU
  `ubuntu-22.04` runner; `docs/saas-evaluation.md` has the table). So `max_workspaces_per_process`
  is set by busy workspaces (a render, the speech model, a stem run), not idle ones (estimate).

The server enforces two things, whatever the cap: an `MlPermit` of 1 per process in front of
Whisper, diarization and Demucs, refused when available memory is under the 4 GB the model needs; and
at most one render, one turn and one ML job in flight per user, so a user cannot queue a second
behind the first. **Waiting** for the render permit is then at most (workspaces in the process minus
one) times the longest render. For a three-minute 200-track render (about 35 s at 11.8 s per minute,
estimate) and 4 workspaces that is about 105 s at worst, which is why the cap starts at 1 and rises
only with the measurement. A queued render reports `job://queued` with its position.

### 2. The wire

`Transport` is not changed except where §2's last table says so. The browser uses cookies on the
same origin.

| Transport | Web |
|---|---|
| `invoke(command, args)` | `POST /api/cmd/:name`, JSON body `args`, header `X-Edytlab-Project` |
| `listen(event, handler)` | one `EventSource` per page on `GET /api/events?project=<id>`, handlers kept in the transport |
| `fileUrl(path)` | `/api/file?project=<id>&p=<encoded path>` |
| `isNative()` | `false` (so `confirm` falls back to `window.confirm`, `lib/confirmAction.ts`) |
| `openDialog`, `saveDialog`, `onFileDrop` | upload and download, below |

**`invoke`.**

- `:name` must be in the registry that phase 1 builds (name to function). A name that is not is 404;
  one that is turned off for the web (§8) is 501 with its reason. A test compares the registry's
  names with the desktop's `generate_handler!` list, so a new command cannot reach one side only.
- Argument keys arrive as the frontend sends them (`disabledTools`, `outPath`); the server
  snake-cases them as Tauri does before it deserialises. Unit results are `null`.
- A success is 200 and the JSON result. A failure is 4xx or 5xx and `{"error": "<the same string>"}`;
  `HttpTransport` rejects with that bare string, because the app and the e2e fake backend both rely
  on a command failing with a plain `String` (`e2e/backend.ts`, "`NO_SESSION`").
  400 bad arguments, 401 no session, 403 not yours, 404 unknown, 409 busy or conflict, 413 too large,
  429 rate limited, 500 `CommandError`.
- **A command that has not answered in 5 s is answered 202 `{"job": id}`** and finishes on the event
  stream as `job://done` with the result or the error. The transport hides this: its promise
  resolves at `job://done`. `send_message` (a turn can last minutes, and the plan gate alone waits up
  to 300 s) and renders take this path with no list of "long commands" to keep. A result is kept 10
  minutes; a client that missed it asks `workspace_status`, a web-only command (turn running, plan
  waiting, jobs, queue position).

**`listen`: SSE, not WebSocket.** Every event goes server to client, and commands already have their
own request, error, auth and rate limit. SSE gives reconnection and `Last-Event-ID` for free, and
cookies authenticate it. A frame is `id: <seq>`, `event: <name>`, `data: <payload>`, with the
event names unchanged (`agent://text-delta` is a legal SSE event name). Rules:

- A comment line every 15 s keeps proxies from closing the stream.
- A ring of the last 512 events or 10 minutes per workspace answers `Last-Event-ID`. A client
  that is too far behind gets `workspace://resync`, on which the transport calls the registered
  resync handlers (the app re-reads `get_session_head`, `list_tracks` and `workspace_status`), so a
  turn that finished while the tab slept does not leave it showing "busy".
- A subscriber must own the workspace; the stream checks it on connect.
- Web-only events: `job://done`, `job://queued`, `workspace://resync`, `workspace://evicted`.
  Never sent on the web: `menu://open-file` and `chatgpt://status`.
- One stream per page, so HTTP/2 is required in production (HTTP/1.1 allows six connections per
  origin).

**`fileUrl`: `GET /api/file`.** Commands keep returning the absolute path of a file on the server (as
`list_tracks`, `render_preview` and `accept_b` do), and the transport turns a path into this URL, as
`convertFileSrc` does, so `Timeline.tsx`, `AuditionPlayer.tsx` and WaveSurfer do not change. The server:

- canonicalises the path and allows only what `allow_assets_in_dir` allows today
  (`commands/project.rs:89`): the project folder, and inside `.audiograph/` only the folders named in
  `tools::preview_cache::CACHE_DIRS`; nothing else under `.audiograph/`;
- serves it with `tower_http::services::ServeFile`, which answers `Range`, `If-Range`, 206, 416 and
  `Accept-Ranges`, which WaveSurfer and `<audio>` need;
- sets `Cache-Control: private, max-age=31536000, immutable` on `derived/`, `generated/`, the
  clipboard and the preview caches, because their names are content hashes (`audio_hash`, and a
  node id for a preview: "a stale hit is not a thing that can happen",
  `crates/tools/src/preview_cache.rs`), and `no-cache` on the rest; `X-Content-Type-Options: nosniff`.

The path in the URL is a name, not a capability: every request is checked again against the
workspace's roots, so a path from another user's history is a 403, whatever it looks like. Absolute
server paths reach the browser; they hold only opaque ids (§4), so they reveal nothing. Egress is
the cost to model: every head change can stream a full preview (about 55 MB for five stereo minutes,
saas-eval §5). Signed URLs and a CDN are for when bytes come from an object store (PR 4 of phase 4),
not before.

**Dialogs and drops.** There is no dialog in the Rust code: `tauri_plugin_dialog::init()`
(`lib.rs:140`) is the only mention; every dialog is a `Transport` call (`App.tsx:596, 900, 923, 940,
1191`, `lib/file-open.ts`, `lib/confirmAction.ts`).

| Today | On the web |
|---|---|
| `openDialog` for audio files (`pickAudioFiles`, `App.tsx:596`) | A file input (`multiple`, `accept` from the filters); each file is uploaded (`PUT /api/uploads/:name`, streamed to disk with a size count) and the promise resolves with the staged paths, so `batch_load` is unchanged |
| `onFileDrop` (`file-open.ts:84`, `Timeline`'s drop) | `drop` listeners on the document; the files are uploaded and the handler gets the staged paths |
| `openDialog({directory: true})` (`pickProjectDirectory`, three call sites: open, new project, Save As) | **Not a transport call on the web.** A seam `lib/projectPicker`: native dialog on the desktop, an in-page list of the user's projects (`list_recent_projects`, which on the server lists the user's projects) with a "new project" name field (`create_project`, a command new in the registry) on the web. It returns the project's path, which `open_project` and `save_project_as` take |
| `saveDialog` (only Export Selection, `App.tsx:1191`) | Resolves a path in the project's `exports/`; the app then calls a new `transport.reveal(path)`: a no-op on the desktop, a download from `GET /api/exports/:name` on the web (`Content-Disposition: attachment`) |
| `menu://open-file` | No native menu; the toolbar button already does the same (`App.tsx:1124`) |

**Auth on every route.** Every route is mounted with a `require_user` layer. Public routes (`/healthz`,
`/auth/*`) are the only exceptions, listed in one table; the router is built from a route table, and
a test requests each route without a session and expects 401 for every one not in that list. The
session is an HttpOnly, Secure, SameSite=Lax cookie issued after sign-in (provider: Supabase Auth, open question 5).
Changes need `Content-Type: application/json` or a custom header, an `Origin` equal to the site,
and CORS is closed, so a cross-site page cannot make a request that changes anything; `GET`
routes change nothing. Phase 3's own dev mode is `--dev-user <name>`, which refuses to bind
anything but loopback.

### 3. The `Host` trait

What `app-core` takes from outside, found with `git grep`:

| Need | Where the desktop does it now | `Host` method | Server |
|---|---|---|---|
| Events | 16 `.emit(` calls: `commands/agent.rs` (9; `emit_agent_event`, `:412`), `commands/markers.rs` (3), `commands/ml.rs` (1; `:313`), `lib.rs` (3: the `tools::progress` sink at `:149`, `menu://open-file`, the ChatGPT status) | `emit(&self, event: &str, payload: Value)` | Appends to the workspace's ring and a `tokio::sync::broadcast` |
| Read grants (the asset scope) | `allow_assets_in_dir` (`commands/project.rs:89`; called by `open_project`, `save_project_as` and `lib.rs:290`) and `allow_asset_file` (`:101`; `tracks.rs:151`) | `grant_read(&self, root: &Path)` | Adds a root to the workspace's `Roots`; the file route reads them |
| Secrets | the `Keychain` trait (`agent_settings.rs:91`, `pub(crate)`, errors typed `keyring::Error`); the keychain is named in 7 desktop files (`agent_settings.rs`, `chatgpt.rs`, `commands/{mcp_servers,mod,settings}.rs`, `lib.rs`, `state.rs`); `ai::chatgpt::store::RefreshTokenStore`; the `<keychain:slot>` lookup in `crates/mcp/src/config.rs` | `secrets(&self) -> Arc<dyn SecretStore>` (one map of slot name to value, the shape of 0009's single `secrets` item) | Per user; backend is an owner decision (§5) |
| Open a URL | `commands/chatgpt.rs:56` (`tauri_plugin_opener::open_url`) for the sign-in and `open_chatgpt_usage` (`:68`) | `open_url(&self, url: &str) -> Result<(), HostError>` | `Unsupported`; the page shows a link |
| Dialogs | none in Rust (above) | none | none |
| Data directories | `edytlab_home()` (`commands/mod.rs:270`, `std::env::home_dir`; callers `project.rs:182, 307, 330`, `recording.rs:167`, `open_project.rs:265`); `lib.rs:536-589` (memory, skills, agents, settings, `mcp.json` under `~/.edytlab`, with `app_data_dir` as fallback); `plugins.rs:68, 76`; `resource_dir` in `diagnostics.rs:28` and `plugins.rs:39`; the process-wide `ml_pipeline::models::set_models_dir` (`ml.rs:292`), `ai::keychain::set_settings_dir`, and `session::live`'s lock folder under `dirs::data_local_dir()` (`live.rs:339`) | `dirs(&self) -> &DataDirs { config, projects, models, resources, locks }` | `config` is the user's `cfg/`; `models` and `resources` are shared and read-only; `locks` is a shared volume path, set through `XDG_DATA_HOME` for the process |
| Path policy | none: the user is trusted with their own disk | `confine(&self, path: &Path, access: Access) -> Result<PathBuf, HostError>` | `Roots` (§7) |
| What this host can do | n/a | `capabilities(&self) -> Capabilities` (recording, stdio MCP, plugins, model download, ChatGPT plan, base-URL override) | Served to the page by a `capabilities` command, so the UI hides what is off (§8) |
| Background tasks | done in 0012 (`app_core::runtime::in_background`) | none | The server registers tokio's spawner |

`TauriHost` (in the desktop crate) wraps an `AppHandle` and keeps today's behaviour exactly:
`confine` canonicalises and allows, `capabilities` is all true, `secrets` is `OsKeychain`.
`ServerHost` is per user. The `Keychain` trait becomes `SecretStore` in `app-core` with a typed error of
its own, so the server does not link `keyring`.

**What depends on 0012.** The names `AppState`, `open_project`, `agent_settings`, `events`, `runtime`
and `CommandError` are in `app-core` only on that branch; `main` still has them in
`apps/desktop/src-tauri/src`. `app-core` depends on `recorder`, and `recorder` on `cpal`
(`crates/recorder/Cargo.toml`), so linking it into the server needs the ALSA development
packages on Linux: PR 1 either puts `punch` behind a feature or the image carries them.
`edytlab-mcp` has the same problem and avoids it by not linking `app-core`.

### 4. Storage

**Project folders on a local volume, per user, in v1.** Layout under a data root:

```
u/<user-id>/cfg/        what ~/.edytlab is on the desktop: memory.md, skills/, agents/,
                        settings.json, provider-settings.json, mcp.json, secrets (§5)
u/<user-id>/p/<proj>/   one project folder, exactly as the desktop makes it
u/<user-id>/uploads/    staged uploads, before they are imported (below)
shared/models/          the ML models, read-only for users
shared/locks/           session::live's lock files
```

Ids are random and opaque, never a name or an email, because absolute paths reach the browser (§2).
The project's display name is in its own `project.json`.

What the existing code assumes, and what follows from it:

1. **A project's absolute path is part of its history.** Clip paths are absolute and part of the node
   id (`relocate.rs`). So a project's path never changes after creation, and an instance that
   mounts the volume mounts it at the same path. Moving a project is `relocate`'s job, and it
   rebinds only clips that name a file in `.audiograph/derived/`, `.audiograph/clipboard/` or
   `generated/` (ADR 0008). **So on the web no clip names a file anywhere else.**
2. **Uploads are imported, not referenced.** `load` leaves a WAV where it is (`docs/agents/audio-store.md`,
   #653), so a staged upload would become a clip source under `uploads/`, which Save As would not
   rebind and a delete of the original project would take with it. The upload handler therefore
   stages the file, checks its header (§7), and then writes it into the project through the audio store
   (ADR 0008's writers: a hash-named file in `derived/`), and `load` is given that file. Test:
   import, Save As, delete the original, render the copy; and a scan of every node file asserting each
   clip path is under the three folders.
3. **Exports** go to `<project>/exports/`, the folder `edytlab-mcp` already uses as a write root.
   Previews and auditions go to `.audiograph/previews/` and `auditions/` (`CACHE_DIRS`), capped by
   `EDYTLAB_PREVIEW_CACHE_BYTES` (saas-eval §5).
4. **The store assumes one writer.** In one process the registry in `session::live` enforces it. Two
   server processes on one volume are refused by `Store::open_shared_strict` and its cross-process
   lock (0010), provided `shared/locks/` is the same folder for both, which is why `locks` is a
   `DataDirs` entry. With an object store (phase 4) a conditional write on `head` is the backstop.
5. **ADR 0011's writers** need no change: the permit surrounds the renderer call only, and
   `render_to_wav` writes wherever `out_path` says, which the server has confined to `exports/` or
   the preview folder before it is called.
6. **Quota.** `storage_report` exists (a `read` tool); the server sums the user's folder at open and
   after each mutating command. Over the quota the workspace refuses further mutating commands until
   space is freed (`compact_session`, delete a project); uploads are refused in advance when
   `used + size > quota`. The overshoot is bounded by one command's output. The quota's value is an
   **Owner** decision (pricing).

**Object storage is phase 4, not 3.** The engine and decoder read paths, so a project must be on a local
filesystem while open; hydrating on open costs a download of the whole project (the 1.65 GB illustration
in saas-eval §5), and point 1 says it must land at the same path. A volume per instance has none of
that cost, but ties a user's data to one region and one machine class until it is snapshotted.

### 5. Keys and providers: an owner decision

What the engineering needs from the decision, not the decision. Options:

| | Bring your own key | Server's keys (managed) | Both |
|---|---|---|---|
| Where the key lives | The user's `SecretStore`, encrypted at rest; used in memory by their agent only; never returned to the browser (`has_api_key_for` answers a bool) | Server configuration, not a user secret | Per provider, the user's key wins |
| LLM cost | Not ours (saas-eval §5) | Ours: needs metering by user, quotas and a price | Both |
| What it needs that does not exist | Encryption at rest (a key-wrapping service or a server master key), rotation, a no-logging rule | Usage accounting from every provider's response, a budget stop mid-turn, abuse handling | Both |
| Attack surface | A stolen server database | A stolen server key funds attackers; one user's runaway turn costs all | Both |

A fourth option, keys held in the browser and sent per request, keeps secrets off the server, but
every command that builds an agent (`save_provider_settings`, `list_models_for`, `send_message`)
would need the key on each call, a turn outlives a request, and a page script can read it.

Decided regardless: **the seam.** `SecretStore` is what the server reads; the dev implementation
is a file in `cfg/`, refused unless `--dev-user` is on. Provider base URLs are fixed by provider id
on the web (saas-eval §7: `save_provider_settings` accepts any `http(s)` URL today), so the
`base_url` argument is refused, and **Ollama is not offered**: its address would be the server's
own `localhost`. The ChatGPT plan is not offered (§8). The encryption backend, metering and
any managed key are not built until the owner chooses.

### 6. ML models on the server

| Model | On disk | CPU and memory | Source |
|---|---|---|---|
| `whisper-base` (`transcribe`) | about 139 MB, 3 files | 1.74 and 3.67 s per audio-minute in two runs on the 4 vCPU GitHub runner (16 to 35 times real time), 4 threads available; peak 816 to 819 MiB resident for 307 s of speech; loading the model and a 7 s clip, 0.85 to 1.88 s | `crates/ml-pipeline/models.json`; `transcribe_cost_probe`, [ML runs 50894303316](https://github.com/laadtushar/edytlab/actions/runs/50894303316) and [50908941727](https://github.com/laadtushar/edytlab/actions/runs/50908941727) |
| `speaker-diarization` (`diarize`) | about 33 MB, 2 files | 4.99 and 13.37 s per audio-minute in the same two runs (4.5 to 12 times real time), no speaker count given; peak 363 to 386 MiB resident for 328 s of a two-person meeting; loading the model and 40 s, 2.8 to 7.5 s | same; `diarize_cost_probe`, same runs |
| `htdemucs` (`separate_stems`) | 170.7 MB, 2 files | 1.6 to 1.7 times real time on 4 vCPUs, using two cores' worth of threads (a 5-minute track in about 3 minutes); peak 2.7 GB for 102 s and 3.0 GB for 306 s; about 4 GB free needed | `docs/agents/ml-models.md`; #868's `stem_memory_probe` reports the resident figures per OS in the `ML` workflow's job summary, not in the docs |

A separation of one audio-minute is about 1.2 core-minutes (3 minutes on 2 cores for 5 minutes),
against about 1/60 core-minute for a typical edit: roughly **70 times** as much, from the figures above
(estimate). That is why it is behind its own permit and not behind the render permit.

- Models are on a shared read-only volume or in the image (`shared/models/`), fetched by an
  operator at image build time, not by users: `download_ml_model`, `cancel_ml_model_download`
  and `remove_ml_model` answer 501, and `ml_model_status` reports what the server has.
- `ort` is built with `load-dynamic`, so the image carries the pinned ONNX Runtime and sets the
  bundle directory from `Host::dirs().resources`; `ml_runtime_status` reports it.
- v1 runs ML in the process, behind `MlPermit` (1) and the 4 GB check, on an instance class with the
  memory for it (about 8 GB, estimate: the 3 GB peak, a render budget and the base). A smaller class
  turns `separate_stems` off in `capabilities`, and the tool list the agent is given omits it.
  GPU workers are saas-eval phase 8.
- PR 0 measured the Whisper and speaker rows with `crates/tools/tests/transcribe_cost_probe.rs`
  and `diarize_cost_probe.rs` (beside `stem_memory_probe`, run in `ml.yml`'s whisper job, numbers
  in its summary). The times are wall clock with all four vCPUs available, not CPU time, so one
  audio-minute costs at most about 15 core-seconds of transcription and 53 of diarization (the slower
  run), against about 36 s of wall time (two cores) for stems: both fit the in-process `MlPermit` model, and
  neither needs the 4 GB check (estimate from the figures above). The audio is a committed fixture
  repeated to five minutes, so long-meeting clustering cost is not covered.

### 7. Security

**Path traversal.** The commands that take a path, from `git grep` over `commands/*.rs`:

| Command | Argument | Web |
|---|---|---|
| `open_project` | `path` | a project id the user owns |
| `save_project_as` | `dest` | a new project id, created by the server |
| `forget_recent_project` | `path` | a project id the user owns |
| `batch_load` | `paths` | staged upload paths only |
| `render_range` | `out_path` | `exports/` of the project |
| `install_plugin` | `source` (`github:` or `local:/abs`) | off |
| `timer_record`, `stop_recording` | `output_path` | off (§8) |

Name-taking commands that build a file name (`read_skill`, `upsert_skill`, `delete_skill`,
`read_agent_profile`, `upsert_agent_profile`, `delete_agent_profile`, `read_memory`,
`write_memory`) already refuse `../x`, `/etc/hosts` and `a/b` (the tests in `commands/mod.rs`); they
join the web's test corpus.

**Tools.** From `docs/tools-reference.md`, 12 of the 115 tools have a path or folder argument, 14
arguments in all. `mcp-server` confines 9 of them (`READ_PATH_ARGS` 5, `WRITE_PATH_ARGS` 3,
`WRITE_DIR_ARGS` 1). The web adds `transcribe`'s `path` as a read, and turns off `batch_apply` (3) and
`apply_recipe` (1), whose paths come from inside a recipe where a check before dispatch cannot see
them (0010). (`export_labels`' `file_name` is text for a cue sheet, not a path.) The web's tool set
is the `FULL` tier plus `transcribe`: 113 of 115.

**Mechanism.**

1. Every path argument of a command goes through `host.confine`, which canonicalises and refuses
   what is outside the workspace's roots: reads under the project and the user's staged uploads,
   writes under `exports/`, never in the audio store's folders. `..` and a symlink out are judged by
   where they land, not how they are spelled (the lesson of #653 that `paths.rs` states).
2. Every tool's path argument goes through one table-driven resolver before dispatch. `paths.rs`
   and the tier tables move from `mcp-server` into `tools` (`tools::confine`, `tools::tiers`), and
   `mcp-server` re-exports them, so the two servers cannot disagree and the web server does not link
   `rmcp`.
3. A scan test, in the style of `main_thread_commands.rs`, fails when a command has a `PathBuf` or a
   path-named `String` parameter that is not in the `PATH_ARGS` table, and `tests/tiers.rs`'s schema
   walk is reused for the tools.
4. The file route confines again at read time (§2), and a project folder gets files only from the
   server, so there is no symlink for a user to plant. A race between canonicalising and opening
   needs write access to the tree, which only the server has; `openat2` with `RESOLVE_BENEATH` is a
   later hardening, not v1.

**Uploads.** Starting values to tune, not measurements:

- 512 MiB per file (about 47 minutes of 48 kHz stereo 16-bit WAV at 192,000 bytes per second), a
  per-user hourly count, and the quota of §4, enforced while streaming.
- The header is read before any decode and refused outside sensible duration, channel count and
  sample rate (saas-eval §7); decoding runs in the API process in v1, and in a resource-limited
  worker with a timeout later.
- JSON bodies are limited to 1 MiB.

**Isolation.** Per-user folders, per-workspace `Roots`, events and subscriptions checked against the
owner, and the process-wide statics of §1 either made per workspace or reasoned shared. The test that
guards it runs two users at once: neither sees the other's events or progress, `cancel_long_running_tool`
by A does not stop B, and A's `GET /api/file` for a path in B's project is 403.

**Rate limits**, per user: a request rate per route class, one turn in flight (409 on a second
`send_message`, saas-eval §7), one render, one ML job, upload bytes per minute; per IP before sign-in.
Values are settings. This adds `axum` and a limiter to the workspace (neither is in `Cargo.lock`
today; `tower` and `tower-http` are), so PR 3 regenerates the notices and watches `Audit` and
FOSSA.

**Off on the web** (saas-eval §7's unsafe rows): MCP servers that run a command (`McpServerConfig::Stdio`,
`commands/mcp_servers.rs:320`; remote ones from an operator allow-list stay), `install_plugin`, any
base-URL override, `batch_apply` and `apply_recipe`. Responses carry a CSP built from the shipped
one (`e2e/vite.config.ts`'s `shippedCsp()`) with `connect-src 'self'`, and HSTS.

### 8. What cannot work on a server

Of the 109 commands: **23 are off**, 6 change meaning, 5 are restricted and the other **75 are served
as they are**. The `capabilities` command tells the page which, and `501` with the reason answers a call
that still arrives.

| Commands | Count | Why | What the web does |
|---|---:|---|---|
| `start_recording`, `stop_recording`, `timer_record`, `punch_record`, `cancel_punch_record`, `get_recording_latency`, `set_recording_latency`, `calibrate_recording_latency`, `cancel_recording_latency` (`recording.rs`) | 9 | They open the server's sound device (`cpal`); latency calibration plays a tone through the user's hardware and listens | Record in the browser with `getUserMedia` and an AudioWorklet, upload the take, and use the existing file-based `punch_in` tool (`take_path`) for punching; the browser's reported latency is applied before upload; no calibration in v1 |
| `chatgpt_status`, `chatgpt_sign_in`, `chatgpt_cancel_sign_in`, `chatgpt_sign_out`, `chatgpt_forget_registration`, `chatgpt_take_pending_message`, `open_chatgpt_usage` | 7 | The sign-in listens on a loopback port and opens a system browser (`ai/src/chatgpt/session.rs`, `commands/chatgpt.rs:56`) | The ChatGPT card is hidden. A hosted sign-in needs its own OAuth registration (**Owner**) |
| `download_ml_model`, `cancel_ml_model_download`, `remove_ml_model` | 3 | Models are the operator's (§6) | The Settings rows show "provided by the server" |
| `install_plugin` | 1 | Downloads and copies code and skills | Off |
| `get_crash_reports`, `set_crash_reports`, `report_webview_error` | 3 | They write local crash files on the user's machine | Off; the server has its own logs. Whether a browser error report goes anywhere is a privacy decision (**Owner**) |
| `open_project`, `save_project_as`, `forget_recent_project`, `list_recent_projects`, `batch_load`, `render_range` | 6 | Take a path or list a disk | Project ids and staged paths (§2, §4, §7) |
| `save_provider_settings`, `test_api_key_for` | 2 | A `base_url` | Refused when present |
| `upsert_mcp_server`, `restart_mcp_server` | 2 | Stdio servers run commands | Remote entries only |
| `install_bundled_skills` | 1 | Writes into the home directory from the app's resources | Runs once when a user is provisioned |

New in the registry for the web, and added to `docs/api-reference.md` and
`website/lib/docs/api-data.ts` when they land: `create_project`, `delete_project`, `workspace_status`,
`capabilities`. `get_keychain_persistence` answers `Durable`. Local audio devices have no web
equivalent in v1 beyond the browser's own, which is a frontend feature.

### 9. A staged build

Each is one PR. "Guard" is the test that tells us it works.

| # | PR | Guard |
|---|---|---|
| 0 | Measurements: an idle workspace's resident memory; Whisper and the speaker pipeline in seconds per audio-minute and peak resident (probes beside `stem_memory_probe`, run in `ml.yml`). Write the numbers into `docs/saas-evaluation.md` and §6 | The probes run; no threshold |
| 1 | After 0012 merges: `Host` and `SecretStore` in `app-core`, `TauriHost`; command bodies move into `app-core` behind a name-to-function registry; the desktop commands become shims, a family at a time | All CLAUDE.md gates; `cargo tree -p app-core` has no `tauri`; a scan test that the registry's names equal `generate_handler!`'s; `main_thread_commands.rs` still reads the moved bodies |
| 2 | Per-workspace progress and cancel; the server's path stops using `ai::keychain` statics (saas-eval §4(b)) | A two-workspace test: A's events and cancel are invisible to B; `git grep "ai::keychain::" crates/web-server` is empty |
| 3 | `crates/web-server`: router, `require_user`, `POST /api/cmd/:name`, error mapping, the 5 s job rule, `--dev-user` on loopback. Adds `axum`; regenerates notices; updates the crate lists (README, `docs/architecture.md`, the developer-guide page, the Repo map, the marketing counts) | `tower::ServiceExt::oneshot` against the router over a fixture project; golden answers of ten read commands equal the desktop's; 401 on every non-public route; unknown name 404 |
| 4 | Events: SSE, the ring, `Last-Event-ID`, resync, `job://*`, `workspace_status` | A turn on `ScriptedExchange` (0007) through the server emits the same event sequence a collecting `Host` sees on the desktop path; reconnect replays; a late client gets `workspace://resync` |
| 5 | Files: `/api/file`, uploads, upload import through the audio store, exports; `tools::confine` and `tools::tiers` extracted from `mcp-server` | Range 206, 416, `If-Range`; a traversal corpus (`..`, encoded dots, a symlink out, absolute, NUL, UNC) on every path-taking route; import, Save As, delete the original, render the copy; every clip path is under the three folders; user A cannot read B |
| 6 | `HttpTransport`, `lib/projectPicker`, `transport.reveal`, build-time choice of transport; `transportImports.test.ts` widened to `fetch` and `EventSource` | Vitest with a fake `fetch` and `EventSource`: errors reject with the bare string, a 202 resolves at `job://done`, `Unlisten` removes the handler |
| 7 | The e2e suite against the real server (below) | `pnpm --filter @edytlab/desktop test:e2e` plus the server run, in CI |
| 8 | Tenancy: `WorkspaceRegistry`, lease, eviction, quota, rate limits, `max_workspaces_per_process` above 1 | Eviction on a fake clock; a busy workspace is never evicted; the two-user test of §7 |
| 9 | Capabilities: the off table of §8, `MlPermit` and its memory check, the shared models folder | One test per row of §8: 501, and absent from the tool list; `MlPermit` refuses below 4 GB |
| 10 | Sign-in through Supabase Auth (open question 5, decided), then the secrets backend (§5, **Owner**) | After the decisions |
| 11 | Docs and site (CLAUDE.md "Staleness sweep"): the privacy page and local-first table for a hosted mode, the user guide, `docs/api-reference.md` | The site tests, `website_tool_docs.rs` |

**The e2e suite against the real server (PR 7).** `e2e/backend.ts` answers each command "from the
Rust source", and `harness.ts` installs `mockIPC`. Pointing the whole suite at a server would lose
what the suite is for, since many specs make the backend answer something specific (`reject`,
`deferred`, `byArg`) to test the page's handling. So two uses:

- **Conformance.** For each read command that has a default `ok` answer in `backend.ts`, call the real server
  on the same fixture project (`audio-fixtures.ts`) and assert the same keys and value types. This
  catches drift both ways, which is what the file's own header worries about.
- **A tagged subset** (`@server`: boot, open a file, labels, plan first) runs with `HttpTransport` and
  a server started by `global-setup.ts` on a temporary data root with `--dev-user` and a scripted
  model behind a `test-support` feature. Specs that override answers stay on `mockIPC`.

### Considered and rejected

- **Serve MCP over HTTP as the web API.** It serves the tools of one project; the page needs the
  other 109 commands and the agent loop (0010 is explicit that it has no agent).
- **A resource-style REST API.** It would duplicate 109 shapes and change `tauri-bridge.ts`.
  Mirroring `invoke` keeps the page's code.
- **WebSocket for events and commands.** One socket loses per-request errors, auth and rate limits,
  and reconnection and replay have to be written.
- **Presigned uploads straight to object storage** (saas-eval §4(e)). They belong with object
  storage, in phase 4.
- **Process per user as the only model.** It would not need PR 2, but wastes memory on idle
  users and is a deployment choice, not a code shape. The registry covers both.
- **Raising `MAX_CONCURRENT_RENDERS` now.** 0011 says it needs the app-level measurement and a
  memory budget; PR 0 starts that.

## How we will know

`cargo test -p web-server` runs the router tests (PRs 3 to 5, 8 and 9), and the e2e job runs the
`@server` subset and the conformance spec. `git grep "tauri" crates/web-server crates/app-core`
finds nothing in code, `cargo tree -p web-server` names neither `tauri` nor `keyring` nor
`rmcp`, and the route table test fails when a route is added without being authenticated or listed
as public.

## Open questions for the owner

1. **Hosting.** A long-lived container platform is needed (a turn can wait 300 s on the plan gate,
   saas-eval §4(f)); the issue names Fly Machines, Railway, Render, ECS and Cloudflare Containers.
   Whether a machine per active user (simple, wasteful when idle) or several workspaces per process
   (needs PR 2 and PR 8), and which region, are open. An instance class with about 8 GB for stems
   (estimate, §6) costs more than one without them.
2. **Key model** (§5): decided 2026-12-20: users bring their own provider key, as in the desktop app. The server holds no shared model key, and nothing is metered for LLM tokens.
3. **Pricing.** What a user gets (quota, ML, managed tokens) and what is metered: storage bytes,
   render and ML CPU-seconds, upload size, LLM tokens if keys are managed. §4's quota and §7's limits
   take their values from it.
4. **Name.** Whether a hosted mode ships as edytlab given the local-first positioning (saas-eval §6),
   which changes the privacy page, the local-first table and the press kit.
5. **Sign-in provider** (Clerk, Auth.js or a Supabase JWT, per the issue): decided 2026-12-21:
   Supabase Auth. The server verifies the token Supabase issues and sets its own session cookie
   (§2); Supabase's free plan pauses a project after seven idle days, so a live deployment is on
   its Pro plan.
6. **First-version scope.** Whether recording in the browser (§8) is needed on day one; whether the
   ChatGPT plan is wanted (a hosted OAuth registration); whether a desktop project can be uploaded as
   a zip (it would need `relocate` to rebind paths, which §4 point 1 limits to three folders).
7. **Retention and reports.** What is kept after a user deletes a project, whether chats survive
   eviction, and whether browser errors are reported anywhere.
