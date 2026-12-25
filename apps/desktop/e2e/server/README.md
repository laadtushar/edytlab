# The app against the real server (ADR 0013 §9 rows 7 and 10)

`pnpm exec playwright test -c playwright.server.config.ts`, after
`cargo build -p web-server --features stand-in-model --bin edytlab-server --example e2e_fixture`.
No IPC is mocked: the app is built with `HttpTransport` and Supabase sign-in,
and every answer comes from `edytlab-server`. Supabase Auth is a local
stand-in (`supabase-standin.mjs`), so the suite needs no network and no
Supabase project. Locally, set `PW_CHROMIUM=/opt/pw-browsers/chromium` where
the pinned Playwright cannot find its own browser.

The servers (`server.ts`): two in dev mode for the wire checks, and one hosted
site per server setting a spec needs, each a server plus a `vite preview` of
the one build that proxies to it.

| Spec | Site | What it proves |
|---|---|---|
| `conformance.spec.ts` | dev mode | `backend.ts`'s answers are the server's; 401, 404, and the web policy's 501s with their reasons |
| `signin.spec.ts` | main, waitlist | The emailed link signs a new person in and survives a reload; sign-out ends the server's session; a link opened again signs no one in; past the account cap a person waits and every command is closed to them; deleting the account removes its folder and the Supabase user |
| `projects.spec.ts` | projects | A project made in the picker opens by its id and is listed after a reload, and the picker reopens straight after a cancel (#1306); another person's id opens nothing |
| `history.spec.ts` | editor | The opened project's head on the status bar; the graph; a rename the server keeps across a reload |
| `labels.spec.ts` | editor | Label edits made elsewhere reach the open page over `/api/events` |
| `limits.spec.ts` | quota, full disk, rate | The storage notice on a 507; a full disk puts a new person on the waitlist; the rate notice and `Retry-After` on a 429 |
| `upload.spec.ts` | projects | Open Audio uploads into the store and loads it as a track |
| `tracks.spec.ts` | projects | Mute kept across a reload, rename from the track menu, duplicate and remove a track, nudge and remove a clip; the track named after the chosen file (expected to fail: Open Audio passes no names to `batch_load` on the web) |
| `render.spec.ts` | projects, render limit | The preview renders on the server and plays from `/api/file`; an exported selection downloads as a WAV; a render past the day's minutes (charged up front) answers 429 with the notice |
| `compare.spec.ts` | projects | From the graph, the head is compared with the load: both sides render on the server and stream from `/api/file`, and Accept B moves the head |
| `skills.spec.ts` | projects | A skill file in the person's folder that does not read is listed in Settings → Skills with why, apart from the skills, and Delete removes it (#1368) |
| `playback.spec.ts` | self-served (page sent by edytlab-server with `--web-root`) | Under the server's own CSP the preview streams from `/api/file` and plays, with no directive broken |
| `restart.spec.ts` | its own self-served server, which it stops and starts | After a server restart (sessions are in memory) the page reloads, trades the Supabase session it holds again with no email, and reopens the project the person was in (#1352) |
| `two-people.spec.ts` | shared (`--max-workspaces 4`) | Two people at once: neither lists or opens the other's project, reads the other's stored audio, gets the other's live updates or usage, or is slowed by the other's rate limit |
| `chat.spec.ts` | chat, chat budget (8 MiB), chat quota (2 MB), all `--stand-in-model` | A whole chat turn: a key saved before the project opened gives it an agent; an edit the agent makes is in the history and on the timeline without a reload; a second message while a turn runs answers 409; a tool the audio budget can never hold is refused as too large and changes nothing; an edit past the storage limit inside a turn is refused and writes nothing; after Save As the agent edits the copy |
| `size-limits.spec.ts` | track limit (`--max-track-minutes 1`), audio budget (`--audio-memory-mib 8`) | An edit near the track ceiling works and one past it answers 422 in words, changes nothing and leaves the project editable; a file longer than the ceiling answers 413 at upload and adds nothing; an upload the audio budget cannot hold answers 503 with `Retry-After`, leaves no staging, and a small file then loads; two uploads at once each load or are told to try again |

The chat sites' server is built with the `stand-in-model` feature and started with
`--stand-in-model`: every agent talks to `crates/web-server/src/stand_in_model.rs`,
which calls the tool a message names (`/tool <name> <json>`) or waits
(`/sleep <ms>`), so everything after the model's answer is the server's own.
A deploy build (`cargo build -p web-server`) has neither, which
`tests/dependency_tree.rs` checks.

Every new account first meets the blocking first-run settings and saves a
placeholder key (`enterKey` in `signIn.ts`); the waitlist and limit specs
that never reach the editor skip it.

## Flows that wait

| Flow | Waits for |
|---|---|
| Plan first, `job://done` for a long turn | the stand-in model answering the plan's one-shot request (it answers none yet) |
| Transcript view and word cuts | a spec (the transcript family is in `policy::SERVED`) |
| Undo path across reloads, window state | a spec (`get_head_trail`, `save_head_trail`, `get_view_state` and `save_view_state` are served) |
| Settings, API keys on the web | a spec, and the web wording for the keychain banner (the settings family is served) |

## Findings that are not failures

- Absolute server paths (`/…/u/<user>/p/<id>/…`) reach the browser in the
  upload answer, `render_preview`'s answer and every `/api/file?p=`. This is
  the chosen design for now ("keep the path, check it", ADR 0013 §2 and §5):
  every route that takes one back checks it, which `two-people.spec.ts`
  covers for `/api/file`.
