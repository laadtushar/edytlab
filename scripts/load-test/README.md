# Hosted-server load test (#1197)

These scripts drive many simulated people at once against a local copy of the hosted server, the deploy kit in `deploy/`, through Caddy. They test how many workspaces fit and what person 21 sees once all 20 are busy. The results are in [`docs/saas-evaluation.md`](../../docs/saas-evaluation.md#load-test-results).

The test needs no accounts and deploys nothing. Sign-in goes through the Supabase stand-in rather than real Supabase, and every person is a made-up `@load.test` address.

## What it needs

- The kit running locally at `https://localhost` (Caddy in front of `edytlab-server`), started with the [stand-in model](../../crates/web-server/src/stand_in_model.rs) and pointed at the stand-in for sign-in. To match the planned free server, give the server service `cpus: 2.0` and keep `MEM_LIMIT=10g`. Set `MAX_ACCOUNTS` high enough for every run since the data folder was last emptied: each run signs in 21 to 26 new people.
- The Supabase stand-in, `apps/desktop/e2e/server/supabase-standin.mjs`, on `http://127.0.0.1:5390`, with port and secret as arguments. Its copy must allow the `https://localhost` origin.
- Node 22 or newer, and Docker (the scripts sample `docker stats` for the server container; set `DOCKER` if it is not `/usr/bin/docker`).
- An audio file to import. The recorded runs used a 4.8-minute, 9.3 MB public-domain mp3.

Caddy's local certificate comes from its internal CA, so set `NODE_TLS_REJECT_UNAUTHORIZED=0`. Do this **only for this local run**, never against a real host.

## Running it

```sh
NODE_TLS_REJECT_UNAUTHORIZED=0 AUDIO=/path/to/song.mp3 node run.mjs all
NODE_TLS_REJECT_UNAUTHORIZED=0 AUDIO=/path/to/song.mp3 TRACKS=128 EXTRA_AFTER_MS=1500 node run.mjs full
```

| Phase | What it does |
|---|---|
| `all` | `N` people (default 20) sign in, make a project, upload and import the file, all at once. Then everyone renders one track at once, then everyone makes it eight tracks and renders at once. Then five more people arrive, which moves the five longest-idle workspaces out, and the first five people read their tracks again. |
| `full` | `N` people set up as above and each grows their project to `TRACKS` tracks. All of them render at once, so every workspace holds a request. After `EXTRA_AFTER_MS`, person 21 signs in and tries to create and open a project. Once the renders finish, person 21 tries again. |

| Variable | Default | Meaning |
|---|---|---|
| `AUDIO` | none | The file each person uploads. |
| `N` | 20 | People in the main group (the server's default workspace limit is 20). |
| `TRACKS` | 32 | Tracks per project in `full`. At 32 tracks, early renders finish and free a place before person 21 arrives. 128 tracks keeps all 20 busy. |
| `EXTRA_AFTER_MS` | 4000 | How long after the renders start person 21 arrives. |
| `FULL_HOLD` | unset | Seconds to hold the full server, after writing `$OUT/full-now`, so a browser can be pointed at it. |
| `SITE`, `STANDIN`, `CONTAINER` | `https://localhost`, `http://127.0.0.1:5390`, `edytlab-server` | Where the server, the stand-in and the container are. |
| `OUT` | `out` | The results folder (`load.jsonl`). |
| `RUN` | time-based | The tag in each made-up email address, so reruns get new people. |

Each line of `load.jsonl` is one phase: status counts, p50/p95/max in milliseconds, and the peak memory and CPU from `docker stats`. On cgroup v1, `docker stats` memory includes file cache, so the peak varies from run to run.

## Gotchas

- Every sign-in comes from one address, and the server allows 20 a minute per address. `signIn` waits out each 429 as told, which is why setup takes several seconds.
- Subscribe to `/api/events` after `open_project`, as the page does. A stream opened earlier ends when `open_project` replaces the workspace, and then `job://done` never arrives.
- Commands send `x-edytlab-project`, as the page does, so an evicted person's next command reopens their project. Without the header it answers 409.
- Empty the data folder and restart the server between series of runs. Otherwise the account cap moves new people to the waitlist (403).
