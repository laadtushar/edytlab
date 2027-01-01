# Frontend state and webview quirks

Read before touching undo/redo, the head trail, lane controls, the session module (`useSession`), the window's mix, WaveSurfer, keyboard or wheel handlers, or confirm/prompt dialogs.

## The session module

- `apps/desktop/src/hooks/useSession.ts` is the only way the window changes the session (ADR 0001, #713). It has two operations, both mutations in one TanStack Query scope, `'session'`, so they run one at a time in the order they were made (#498):
  - `edit(name, args, { hold })`: a command that returns a new head (a track control, a marker, a template, a transcript cut, a load, naming a node). The head it returns is adopted inside the turn.
  - `move(request)`: `undo`, `redo`, `setHead` (Set as head), `acceptB`, `open` (a project), `saveAs` and `reconcile` (a punch-in has landed). The session moved by itself, so every held lane control is let go of and every read is made again. `agent://node-created` is the assistant's move and is heard in the module itself.

### Adding a session-changing command

- **A new session-changing command is one entry** in `apps/desktop/src/lib/sessionCommands.ts` (`edits`, or `moves`).
- An `edits` entry's type has no default for what head it returns (`head`) or which reads it changes (`reads`, from `lib/sessionReads.ts`), so a command that drops its head (#232) or names no reads does not compile.
- Its sample goes in `SAMPLES` in `useSession.session.test.tsx`, which is typed to need one per entry and checks that each entry's head is adopted.

### Import boundaries

- **Only `src/lib/transport/tauri.ts` may import `@tauri-apps/*`, and only `src/lib/transport/http.ts` may call `fetch` or use `EventSource`** (`__tests__/transportImports.test.ts`, #1101, ADR 0013 §9).
  - Commands, events, file URLs, dialogs, file drops and `reveal` (hand over a written file: nothing on the desktop, a download in the browser) go through `transport` (`src/lib/transport`).
  - The build picks the implementation: `VITE_EDYTLAB_TRANSPORT=http` for the browser, unset for the desktop.
  - Take a new native call as a `Transport` method with a body in both, not an import.
  - Picking a project folder is `lib/projectPicker`, not `openDialog({directory: true})`, because the browser has no folders to pick.
- **Only `useSession` may import `lib/sessionCommands.ts` or `hooks/useSessionHead.ts`** (`__tests__/sessionBoundary.test.ts`; the app has no ESLint, so it is a vitest import test).
  - `tauri-bridge.ts` does not export the session commands, and no other file may name their IPC commands, so there is no way to send one outside the line, to drop the head it returns, or to move the head from a handler.
  - This replaced the two regex scans of `App.tsx` (`headIsApplied`, `sessionQueueCoverage`); `findViolations` is tested on a file that breaks each rule.
  - Do not widen the allowed importers: take the operation from `useSession`, and hand a component a prop instead of a command.

### Reads and the stale mix

- **Reads are queries under `['session', …]`** (`lib/sessionReads.ts`): tracks, graph, labels (`useMarkers`), transcript (`useTranscript`), render warnings (`useRenderWarnings`, per node).
  - A turn cancels the reads it can change before it runs and asks for them again when it settles, from its entry's `reads`; a failed edit is read back too, so a refused value goes back to the session's.
  - A turn does not wait for its reads, so the next edit goes out at once.
  - The track read is `structuralSharing: false`, so every adopted read hands out new `TrackSummary` and `clips` references (the lanes re-sync on identity).
  - `graphVersion`, `refreshKey` and numbered reads are gone: to read something again, invalidate its key.
- **The mix is stale by comparison only:** `mixIsStale` compares the mix's node with the node shown.
  - A render also carries `useSession().edition`, which goes up when an edit adopts a head, the assistant makes a node, a project opens or a punch lands; a render from an older edition is no mix at all (the "preview not rendered" hint), so no handler clears it by hand.
  - Undo, redo, Set as head and Accept B do not count: the mix of the node they leave is still that node's, and the "preview out of date" badge says it is not the one shown.

### Deliberately not built

ADR 0001 decision 5 has the module record the assistant turn's start and end. What it gives that for (the assistant's moves release held controls like any other move) is `agent://node-created`, handled as a move (`App.sessionMoves.test.tsx`, `useSession.session.test.tsx`). A turn-start event would have no consumer: edits during the turn stay allowed, so held controls must not be released at its start, and `agent://done` already invalidates the graph. Add the event only with a reader that needs it (#713).

## Undo, redo and the head trail

### Which path undo follows

- Undo/redo follow the path the user took (`apps/desktop/src/lib/headTrail.ts`, held by `useSessionHead`, which `useSession` composes), never `node.parent` alone. Node ids hash state only, so a revisited state keeps its first parent (#398).
- Every frontend head move goes through `useSessionHead`'s `setHeadLocal` (an edit, the assistant, Set as head, Accept B) or `resetHead` (opening a project), and only `useSession` can call them, from `edit`, `move` and `agent://node-created`.
- `GraphView` never calls `set_head_to` itself (Set as head is the `setHead` move App sends, `onSetHead`), and anything showing session state is a query that the turn that moved the head reads again, since `set_head_to` emits no event.
- The History graph is the `graph` query, read by `GraphView` itself: it is invalidated by every head-moving turn and project opening, by `agent://done` (a `name_node` label moves no head), and by every `forgetRemoved` (a compaction ending, a refused undo).
- A click on a graph bubble is a preview, not a head move (#522): it lives in `useGraphPreview`, apart from `head`, so the saved path only follows moves the store made, and it reads nothing; do not make it a move.
- The window keeps the undo rule and the store keeps the file (#568). Move the rule into the store only for a client that does not run this UI, two tabs or users on one project, an agent tool that undoes along the path, or another head-desync bug.
- A compaction deletes nodes the path can name, so `forgetRemoved` drops them when `compact_session` ends (a turn in the line), and undo/redo skip, rather than retry, a step the store refuses for a node its `get_graph` list no longer has (#595).

### The path survives a restart (#453)

- `useSessionHead` saves the path with the project (`save_head_trail` -> `.audiograph/trail.json`, `crates/session/src/trail.rs`) after every move, and reads it back (`get_head_trail`) at launch and in `restoreView`, whose answer the `open` move hands to `resetHead(head, saved)`; it is taken only if it ends at the head the project opened on.
- The save goes through `lib/trailWriter.ts`, never through the line: one in flight, the newest replaces any waiting, and no edit waits for the disk.
- A missing or corrupt file is an empty path and never blocks opening a project.
- A new head-moving path must be a `move` or an `edit` so the file stays in step.

## Lane controls

A lane control the user has set (gain or pan slider, mute, solo) is the user's until the session confirms it (#596). `Timeline` copies whatever `tracks` it is handed into its lanes, so a track-list read requested before the user's next input and landing after it used to put the older value back: a flicker, or a lost key tap, since the key-up then committed the value the session already held and `commitSlider` sent nothing.

### How a value is held

- The held value is not state of its own (`lib/heldControls.ts` is only the overlay). It is, in turn:
  1. the slider's input value before its commit (`holdInput`, a draft in `useSession`);
  2. then the `variables` of the edit that commits it (`edit(..., { hold })`);
  3. then those of a `confirm` mutation that is pending until the first track read asked for after the commit was answered has landed.
- Failed, cancelled or obsolete reads confirm nothing, because each turn cancels the reads in flight when it starts.
- `useSession().tracks` is the list with the held values laid over it (what the lanes draw), `sessionTracks` the session's own, which a commit compares against.
- `sentValue` (the last value sent and not yet confirmed) is what makes 0 -> -3 -> 0 send the final 0, and `dropInput` is a release or blur that needed no commit.

### Releasing held values

- Every `move`, and `agent://node-created`, lets go of everything held before it (`epoch`): undo, redo, Set as head, A/B compare's Accept B, opening a project, Save As and the assistant's edits.
- A refused commit is handed back like any other, with the session's value.

### Adding a lane control

A new lane control that shows its value ahead of its commit passes `hold` to `edit` and, if it has an input event, calls `holdInput`.

### Tests

- `App.laneControls.test.tsx` pins it in jsdom (undo, opening a project) and `e2e/lane-readback.spec.ts` with real key events.
- `App.sessionMoves.test.tsx` pins Accept B and the assistant's edits, `useSession.session.test.tsx` the module itself, and `e2e/accept-b.spec.ts` Accept B in Chromium.

## The window's mix

### Media errors

**No media element gets an `asset:` address** (#1339): WebKitGTK cannot play a custom URI scheme (tauri-apps/tauri#3725), so on Linux the element ends on MEDIA_ERR_SRC_NOT_SUPPORTED. A lane drawn from the backend's peaks loads with `ws.load("", peaks, duration)` and its element has no source at all (a lane never plays); the decode fallback (spectrogram on) loads `await transport.mediaUrl(path)`, which WaveSurfer fetches into a `blob:` (the media server answers CORS for the app's own page only); anything that plays (the mix players, `AuditionPlayer`) streams from `await transport.mediaUrl(path)`. Since #1370 the media server is the window's only way to read a file: the asset protocol is not compiled in, `transport.fileUrl` is gone, and `mediaUrl` rejects when the server cannot start (the caller shows the error) instead of falling back. Pinned by `Timeline.laneMedia.test.tsx`, `auditionPlayback.test.tsx` and `e2e/lane-media-source.spec.ts`; only the native suite shows the error itself (`4-playback-keys`, which CI's `native (linux, trial)` job runs, fails on it).

**A mix player listens for its element's `error`** (#1138). WaveSurfer's `load()` awaits `loadedmetadata`, so a media error never settles it: with no listener the load said nothing and Play stayed disabled.

- The load effect subscribes the incoming player's `error` for that load and acts only when the element itself holds an error (a failed fetch rejects `load()` too, and the `catch` owns that, the #607 re-render included).
- It reloads the element (`media.load()`, which recovers WebKitGTK's flaky blob source on an unchanged file) up to `MIX_MEDIA_RETRIES` times, then shows "Couldn't play the preview. Press Preview to render it again." (#1457), with the code in the console only. A load that `catch` rejects for another reason still reads "Could not load the mix: …".
- The lanes handle the same case in their own effect.
- Pinned by `Timeline.mixMediaError.test.tsx`.

### Streaming

**The mix players stream** (#1220): load with `to.load(await transport.mediaUrl(path), MIX_PEAKS)`, so WaveSurfer never fetches or decodes the mix. Always load the mix from `transport.mediaUrl`, never fetched whole: a blob of a long mix costs gigabytes. A file that is gone (#607) shows up as the media element's error, and the player asks for the mix again after its retries.

### The preview cache hold

The mix the window plays is held in the preview cache (#607, #635). The transport streams its file, reading it again as it plays and whenever the timeline mounts (the timeline stays mounted behind the Graph and Transcript tabs since #1458), and an entry the agent's renders, an audition or a compare had evicted meanwhile was a "Could not load the mix".

- The window's `render_preview` command (Play, Preview and a graph preview) holds the entry it returns in `Workspace::window_mix` (`window_mix.rs`, a `tools::preview_cache::Held`): the next `render_preview` replaces the hold, a project change releases it, a render that fails changes nothing, and the agent's tools render into the same cache with no hold of their own.
- A held entry is outside the cap, so `previews/` is bounded by the cap plus the A/B compare's pair (`compare.rs`, #575) plus this one mix.
- A mix gone anyway (a cache cleared by hand) is rendered again by the timeline that finds it missing, once for each path (`Timeline.mixMissing.test.tsx`, `e2e/mix-evicted.spec.ts`).
- The slot's lock is taken alone, and the hold a replace or release hands back is dropped after unlocking it, because dropping a hold evicts (`release_window_mix` in "One live Store per project folder", `docs/agents/tauri-conventions.md`).

### Play never sounds an older mix (#1119)

**A press of Play never sounds a mix older than the one the transport was given**: `mixPath`, which is the current head's mix, or the chosen side's in A/B compare.

- A transport that is already playing keeps its mix until the new one loads, then crossfades; no press is involved.
- A new mix loads onto the idle player while the old one stays on the transport, and Play stays enabled by the old one's duration. So a press while the current mix is still loading (`loadedMixPath !== mixPath`, as after Preview answers) parks a pending play, shown as busy like a play that renders first, and the pending-play effect starts it once the load lands.
- A load that failed plays nothing, and `TimelineHandle.pause` (which punch-in calls) takes a parked play back.
- Every way to start playback (the button, Space, `TimelineHandle.play`) goes through `togglePlay`, so a new one must too.
- The play button's `data-mix-loaded` says whether the transport holds the mix it was given: scripts wait on it after Preview (`mixLoaded` in `e2e-native/stories/helpers.mjs`), not on Play being enabled.
- Pinned by `Timeline.playRenders.test.tsx` and `e2e/play-renders-preview.spec.ts`.

## Dialogs

- **Confirm.** Always write `if (!(await confirmAction(...))) return;` (`src/lib/confirmAction.ts`). In the packaged app `window.confirm` is async (tauri-plugin-dialog's init script), so `if (!window.confirm(...)) return;` never returns and Cancel is ignored (#544). `confirmAction` asks the plugin's `confirm()` inside Tauri and awaits `window.confirm` elsewhere, because in 2.7.x the swapped-in `confirm` asks for a `plugin:dialog|confirm` command the crate no longer registers.
- **Prompt.** Ask for text in a box in the page (the label lane's name box, which the ruler's add-marker opens too, #548). `window.prompt` is not polyfilled and macOS webviews return null, and `noWindowPrompt.test.ts` fails a call to it.

## WaveSurfer, React and keyboard quirks

- `wsRef.current.zoom()` throws "No audio loaded" when WaveSurfer has no decoded data. Always guard with `if (!wsRef.current || duration === 0) return` and include `duration` in the useEffect dep array.
- React's `onWheel` is passive in Chromium/Tauri: Ctrl+scroll requires `el.addEventListener("wheel", handler, { passive: false })` via useEffect, not the `onWheel` JSX prop.
- Window-level `keydown` listeners do NOT stop each other via `e.stopPropagation()`. Guard with a state variable (e.g., `!showShortcuts`) instead.
- Keyboard shortcut handlers in App.tsx that should fire without audio must be placed **before** `if (!timelineRef.current) return`, not after.

## Bot check (browser build sign-in)

### What it is

- The browser build's sign-in page (`components/SignInGate.tsx`) can ask for Cloudflare Turnstile before it sends a sign-in link, and before the fresh link that deleting an account needs (Supabase Auth's CAPTCHA protection covers `/otp`; the PKCE exchange and refresh are exempt, so nothing else needs a token).
- It is off unless the build sets `VITE_BOT_CHECK_ORIGIN`; the desktop never shows it.
- Design and sources: `/mnt/project-files/saas/bot-check/design.md`.

### Turnstile never runs on the app's origin

- `auth-js` keeps the refresh token in `localStorage`, so the app's CSP must never gain a third-party script or `'unsafe-inline'` for scripts.
- The widget runs on a page of its own, `check/index.html` + `src/checkPage/`, built by `pnpm --filter @edytlab/desktop build:check` into `dist-check/` (never copied into `--web-root`) and served from its own origin (`check.<domain>`, a Caddy site with no proxy; deploy kit).
- The app frames it (`components/BotCheck.tsx`) and the server adds only `frame-src <check origin>` (`edytlab-server --frame-src`, which refuses the server's own `--origin` and plain http off loopback).

### Security rules

The security review set these rules (2026-12-22), each with a test in `__tests__/botCheck.test.tsx` or `crates/web-server/tests/security_headers.rs`:

- The frame's `sandbox` is `allow-scripts allow-same-origin allow-popups` (never top-navigation or forms: an unsandboxed check frame could move the app's tab).
- A message counts only from the exact check origin and that frame's own window, and only its `type` and `token` fields are read (`lib/botCheck.ts` `checkMessage`).
- A token is used once, never logged, stored or put in a URL.
- `reset` is posted with the check origin as target.
- The check page posts only to the build's `VITE_APP_ORIGIN`.
- `VITE_BOT_CHECK_ORIGIN` equal to the app's own origin, not https (bar localhost) or not a bare origin stops sign-in with an error rather than going on without the check (`botCheckSetting`).
- A POST from the check origin gets 403 from the Origin check: keep cookies `__Host-` and keep every state-changing route off GET, or move the check page to another registrable domain.

### The sign-in code never reaches a log

- Supabase's sign-in redirect lands on `/?code=...`, and that code signs the browser in. A request log on `edytlab-server` (a `TraceLayer` in `routes::router`, or any line that prints a request) and the deploy kit's Caddy access log record the path only, never the query string (#1341). Nothing logs requests today.

### Turning it on

Two steps in this order; the other way round, every sign-in fails:

1. Deploy with the check origin set (Supabase ignores tokens while CAPTCHA is off).
2. Turn CAPTCHA on in Supabase with the Turnstile secret key.

### Testing

Cloudflare's test site keys (`1x00000000000000000000AA` passes, `2x00000000000000000000AB` fails, `3x00000000000000000000FF` needs a click) and secrets (`1x0000000000000000000000000000000AA` passes, `2x…AA` fails) work on any hostname; the passing token is `XXXX.DUMMY.TOKEN.XXXX`. A real-browser run against the real server and Cloudflare's siteverify: `/mnt/project-files/saas/bot-check/real-browser/`.
