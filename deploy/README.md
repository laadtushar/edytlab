# Deploying edytlab-server

One VM runs the server and Caddy with Docker Compose. The same files work on
an arm64 host (Oracle Cloud A1) and an x86 host (AWS m7i-flex, OVH VPS);
only `.env` differs. Nothing here creates an account or a cloud resource:
The owner creates the VM, the DNS record, the backup bucket and the Supabase
project by hand.

| File | What it does |
|---|---|
| `Dockerfile` | Builds `edytlab-server` (`cargo build -p web-server` only) for `linux/amd64` or `linux/arm64`, cross-compiling on the build machine, and adds ONNX Runtime 1.23.2 for that architecture from Microsoft's NuGet package (both digests pinned). |
| `compose.yaml` | The server (memory-limited for the job limiter, #1188) and Caddy. |
| `Caddyfile` | TLS, HTTP/2 and HTTP/3 in front of the server, with SSE flushing, 15-minute timeouts and 520 MB bodies. The server serves the web app itself (`--web-root`). |
| `.env.example` | Per-host settings: domain, Supabase URL, memory limit, quota, folders. |
| `provision.sh` | Once per new VM: Docker, firewall, folders, the API-key encryption key, the log, alert and backup timers. |
| `deploy.sh` | Refuses builds the security review ruled out; builds the web app (no source maps, the host's Supabase URL and publishable key) and the image for the host's architecture; pushes the web build and the resources folder root-owned; streams the image over SSH (no registry) and restarts Compose. |
| `backup/` | Nightly restic backup of the data folder to Oracle Object Storage (free, same account), nothing kept past 30 days; stops itself before the bucket passes 15 GB of the 20 GB free limit; a 5% read-back check each Sunday. |
| `restore/` | `edytlab-forget-deleted.sh`: after a restore, deletes again the accounts deleted since that backup (Restoring, below). |
| `alert/` | Owner alerts at no cost: the data disk at 50% full (the server refuses writes at 60%), the journal past 500 MB, and any failed backup, to the journal, the SSH login banner and, once configured, mail through Resend. |
| `logs/` | Every server log in one place, the journal, and nothing kept past 30 days, deleted daily by the clock; capped at 1 GB (Logs, below). |

## What must stay the same on every host

- **The container path `/data`.** Project paths inside the data folder are
  absolute (ADR 0013 §4), so a move copies the folder and keeps the path.
- **The key file.** `/etc/edytlab/server.key` (`<key-id> <base64 of 32
  bytes>` per line) seals users' stored API keys (#1185). It lives outside
  the data folder and is never in a backup; move it by hand and keep a copy
  offline with the restic password. Lose it and every user must enter their
  API keys again. Rotate by adding a new first line, running the server
  once with `--rewrap-secrets`, then removing the old line.
- **The Supabase project.** User ids are the token's `sub`; a new project
  means new ids and orphaned folders.

## First bring-up

1. Create the VM (Ubuntu 24.04). Open 22, 80, 443/tcp and 443/udp in the
   provider's firewall (Oracle security list, AWS security group).
2. `scp -r deploy host:` then on the host `cd deploy && sudo bash provision.sh`.
   Copy the printed key file offline.
3. Models into `/srv/edytlab/models` (run on the host from a checkout):
   `scripts/fetch-ml-model.sh whisper-base /srv/edytlab/models/whisper-base`,
   the same for `speaker-diarization` and `htdemucs` (about 330 MB, all
   size- and SHA-256-checked).
4. The web app and the resources folder (templates, bundled skills,
   third-party notices) are built and copied by `deploy.sh`, owned by root.
5. `/srv/edytlab/app/.env` from `.env.example`; `/etc/edytlab/backup.env`
   as `backup/edytlab-backup.sh` describes (bucket steps under Backups);
   optionally `/etc/edytlab/alert.env` as `alert/edytlab-alert.sh` describes.
6. DNS: an A record for `SITE_HOST` at the VM, **DNS only** in Cloudflare
   (the proxy caps uploads at 100 MB), TTL 60 s.
7. From your machine, at the repository root: `deploy/deploy.sh <host> owner`
   (only the owner signs in). The script refuses a commit that has the web
   server without its allow list (1182). `testers` (the private test) and
   `public` also need the agent's file guard (#1191) and the key store
   (#1185); opening sign-up to the public needs the owner's own OK as well.
8. After a day up, check that the journal's 1 GB holds 30 days:
   `journalctl -u ssh --since -1d | wc -l`, `journalctl -k --since -1d | wc -l`
   and `journalctl --disk-usage`. Together under about 15,000 lines a day is
   safe. Above that, set `ufw logging low`, or switch ufw logging off and keep
   sshd's own lines.
9. Before testers, time one render on this server. The 20 minutes of render
   time were sized on x86: a one-hour podcast project (two voices with 78 cuts
   each, high-pass, low-pass and a limiter on each, a stereo music bed, a
   master limiter) renders in 27.9 s on 4 vCPU, so about 43 full renders a
   day. On Arm that is an estimate (1.5 to 2 times slower, about 21 to 29
   renders). Export that project once as the owner with test audio, and note
   the time the export took. If 20 minutes holds fewer than about 20 full
   renders, raise `RENDER_MINUTES_PER_DAY` with the owner's OK.

## Rules from the security review

`deploy.sh` checks the first, third and fifth; the rest are in `compose.yaml`.

- Never deploy the web server (1170) without its allow list (1182).
- Before anyone but the owner signs in, the private test included: the
  agent's file guard (#1191) and the key store (#1185).
- Before testers sign in, the fix for #1335 must be on main: after opening a
  project (or Save As) the web never builds the agent, so chat answers "no
  agent configured". Its PR is not open yet; `deploy.sh testers` gains a
  check for it once the fix's code is known.
- `--proxy-hops N` is the exact number of proxies in front of the server:
  1 here (Caddy; Cloudflare is DNS only), 2 if Cloudflare proxies. The
  server port is reachable only from the proxy (8787 is not published), and
  each hop is firewalled to the one before it, so no request skips a hop.
- The web build has no source maps; `--web-root` names only the build
  folder, mounted read-only.
- The resources folder (`--resources-dir`, and `--bundled-skills` inside it)
  is owned by root and read-only to the server user, because every user's
  templates and notices come from it. `deploy.sh` pushes it with
  `--chown=root:root` and refuses to start if anything in it, or in the web
  folder, is not root-owned or is writable by anyone but root.
- The Supabase secret key file is chmod 600 and outside `--data-root`.
- One server process per data root. Storage quota counts live in the
  process's memory, so a second process on the same folder would allow its
  own overshoot. Compose stops the old container before starting the new
  one (checked 23 Dec), `container_name` makes Docker refuse a second copy
  even from another compose project, and `deploy.sh` stops if more than one
  running container mounts the data folder. Never `docker compose run
  server`, and never start the image by hand on a live host's data.
- The server runs as its own system user (uid 65532, `edytlab` on the host),
  and `--data-root` is that user's alone, mode 0700. No other service,
  shared volume or backup agent with write access touches it.
- Files and folders the server makes get a 0077 umask. Docker has no umask
  setting and the image has no shell to set one, so the server sets it
  itself as the first thing in main (on main since d304457; checked on
  96dd36e, `crates/web-server/src/main.rs`).

- No daily limit is 0 on a deployed server, because 0 turns that limit off:
  `deploy.sh` refuses 0 (any spelling) for render time, the three AI tools,
  import time, editing time and both download limits.
- `--import-minutes-per-day` (#1286, on main as d085fd7) counts the minutes
  a user's uploads spend importing (holding the one import slot), not
  minutes of audio. Default 30.
- Account deletion could open to the public only after #1250 (an import kept
  writing after its client disconnected); #1250 is fixed on main (d085fd7).
- **The edit size limits and the audio budget** are on main: PR 1324
  (9a99edb) and its review's fixes for a server short of memory, PR 1325
  (435ace0; the worst: silencing part of a stereo track could silence the
  wrong samples). `deploy.sh testers` and `public` refuse a commit without
  both, and pass from 435ace0 on (stand-in run, 23 Dec). The script passing
  is not an OK to invite anyone: that is the owner's yes. The container
  has a memory limit (`mem_limit`, swap included) and
  `restart: unless-stopped`, so Docker starts the server again after a crash
  or an out-of-memory kill (crash restart checked on the real image, 22 Dec).
- Before public opening, the account cap (`--max-accounts`, #1194) and
  Turnstile in Supabase are both on: together they stop one person using
  several accounts back to back to get round the daily limits.

## Checklist before public opening

Each item is done only when it holds on the deployed server.

- [ ] The owner has said yes to opening sign-up to the public.
- [x] `--max-accounts` is in the start command (#1275, on main).
- [ ] The bot check is deployed (`CHECK_HOST` set) and tested, and only
      then Turnstile is on in Supabase (Authentication, Bot and Abuse
      Protection); "Order at launch" under Bot check.
- [x] `--import-minutes-per-day` is in the start command and not 0 (#1286,
      on main as d085fd7; 30, the owner's choice).
- [x] `--proxy-hops` matches the proxies in front of the server: 1 for
      Caddy (#1275, on main). Change it if Cloudflare starts proxying.
- [x] `--supabase-secret-key-file` is in the start command (#1287, on
      main); the server refuses a file that is not chmod 600 or sits inside
      the data root.
- [ ] The Supabase secret key is pasted into
      `/etc/edytlab/supabase-secret.key` on the host (the owner, by hand).
- [x] #1250 is on main (d085fd7), so account deletion may open with the
      public opening.
- [ ] `deploy/deploy.sh <host> public` passed its checks. It refuses unless
      `CHECK_HOST` is set and Supabase answers a sign-in request that has
      no CAPTCHA token with `captcha_failed` (an invalid address, so no mail
      is sent either way; with CAPTCHA off today it answers
      `validation_failed`, checked 23 Dec).

## Bot check (Turnstile, on main since PR 1310)

The sign-in page can ask for Cloudflare Turnstile before it sends a sign-in
link. The widget never runs on the app's origin (the browser keeps the
Supabase refresh token there): it runs on a page of its own at
`https://check.<domain>`, which the sign-in page frames.

Off while `CHECK_HOST` is empty in `.env`. With it set, `deploy.sh`:
- refuses a `CHECK_HOST` equal to `SITE_HOST`, with a scheme or path, or
  without `TURNSTILE_SITE_KEY`;
- builds the web app with `VITE_BOT_CHECK_ORIGIN=https://$CHECK_HOST`, and
  the check page on its own (`vite.check.config.ts`, no source maps), and
  pushes the page root-owned to `/srv/edytlab/check`;
- installs `check.caddy` as Caddy's second site (static files only, no proxy
  to the server, its own CSP), and removes it again when `CHECK_HOST` is
  emptied;
- compose turns the same `CHECK_HOST` into `--frame-src=https://$CHECK_HOST`.

Change `CHECK_HOST` only by running `deploy.sh`, so the page, Caddy's site
and the flag move together. The Turnstile **secret** key never goes on the
server: only into the Supabase dashboard.

### Order at launch

Each step is done only when its check holds. Turned on in Supabase too
early, CAPTCHA blocks every sign-in, because the page sends no token yet.

1. The owner creates the Turnstile widget (free plan) with hostname
   `check.<domain>`, and OKs the DNS record `check.<domain>`: A record to
   the server, DNS only, like the app's. Done when
   `dig +short check.<domain>` gives the server's address.
2. `TURNSTILE_SITE_KEY` and `CHECK_HOST` into `.env`, then
   `deploy/deploy.sh <host> <audience>`. Done when it prints "bot check:
   https://check.<domain>/ answers".
3. Test, with CAPTCHA still off in Supabase. Done when all hold:
   - `curl -sI https://check.<domain>/` shows the check page's
     Content-Security-Policy, and `curl -so /dev/null -w '%{http_code}'
     https://check.<domain>/api/cmd/x` gives 404;
   - the app's CSP (`curl -sI https://<SITE_HOST>/`) has
     `frame-src https://check.<domain>` and `connect-src` with the Supabase
     origin;
   - in a browser, the sign-in page shows the check, passes it, and the
     sign-in email arrives and signs in.
4. Only then the owner turns on CAPTCHA in Supabase (Authentication, Bot and
   Abuse Protection, Turnstile) with the secret key. Done when a fresh
   sign-in from a private window still works. If it fails, turn CAPTCHA off
   again first; that restores sign-in at once.

Rules that must keep holding (security review): the app's cookies stay
`__Host-` (no `Domain=`), and no GET on the app server changes state. If
either changes, the check page must move to another registrable domain.

## Flags

`compose.yaml` passes the flags on main as of 9a99edb (PR 1324, 2026-12-23) and lists
the ones still in branches, commented, with the PR that adds each. Check it
against `edytlab-server --help` of the image you deploy.

The audio budget (PR 1324) comes from the container's memory limit: the
server reads `mem_limit` (cgroup v2) and gives decoded audio what is left
after 4 GiB for stem separation and 2 GiB for itself, never under 2 GiB. At
`MEM_LIMIT=10g` that is 4 GiB: one edit of a 60-minute track (input and
result, about 2.6 GiB) fits beside an upload, a second waits as busy. At
`6500m` it is the 2 GiB floor, so edits of tracks over about 45 minutes are
refused as busy there. `MEM_LIMIT` has no default: compose refuses to start
without it.

The server reads only cgroup v2 (`memory.max`). On a cgroup v1 Docker host
it cannot see `mem_limit` and sizes the budget from the whole machine
instead (seen on a v1 host, 23 Dec: 9943 MiB at every `MEM_LIMIT`), so
`deploy.sh` refuses a host that is not cgroup v2 (Ubuntu 24.04 is), and
after starting checks that the logged budget is exactly what `MEM_LIMIT`
gives.
From PR 1327 the line also names its source (`..., from the cgroup v2
memory limit (10240 MiB)`); where it does, `deploy.sh` requires the cgroup
v2 limit equal to `MEM_LIMIT`, and refuses the machine's memory, a cgroup v1
limit or `--audio-memory-mib`.
Compose passes `--audio-memory-user-percent` from
`AUDIO_MEMORY_USER_PERCENT` (default 50: one user may hold at most that
share of the budget while another user holds any), and the line ends with
`; one user at most 50% of it while another user holds any`. `deploy.sh`
accepts the line with or without that ending, nothing else after it, and,
where the ending is there, only the share `.env` sets. It refuses a share
outside 1-99, because 100 lets one user take the whole budget, and a
`DISK_HIGH_WATER` of 100 or more, because the server skips the disk mark
there.

No separate `--connect-src` is needed for Supabase any more: since PR 1300
the server adds `--supabase-url`'s origin to the CSP's `connect-src` itself.
Web chat (1302) and A/B compare (1301) need no new flags.

Per-user daily limits (UTC day). Rendering: 20 minutes of render time a day
(the time the server spends rendering, not the length of the audio). A render
that runs out partway is stopped, and nothing is saved. Minutes of audio:
stems 30, transcription 120, speakers 60 (the owner's choice, 21 Dec). Import
time: 30 minutes of importing. Editing: 30 minutes a day of agent tools
working on audio (the owner's choice, 23 Dec), one tool at a time on 2 cores.
While two users hold decoded audio, each may grow to at most half the budget.
The usage counter line (`--counters-minutes`, every 15 minutes by default)
is left at the server's default. Longest track an edit may make: 60 minutes
(`--max-track-minutes`, PR 1324). Downloads (#1389): 10 GiB per user a day,
project archives (the Download button) and exports together, and 250 GB a
day for the whole server, past which a download answers 503; at most 4
project downloads at once and 1 per user, each for at most 2 hours
(`--download-gib-per-day`, `--server-download-gb-per-day`; the owner's card,
23 Dec). `deploy.sh` refuses 0 for either, which turns it off. Caddy does
not compress the archives (`application/zip` is not in its encode list).
Set in `.env`.

## Updating

1. `deploy/deploy.sh <host> <audience>` from a clean checkout of the new
   main: it refuses a working tree with changes or untracked files (its
   checks read the commit, its builds read the tree), and an `.env` line
   that is not plain `KEY=value` (compose also reads `export KEY=`,
   `KEY = value` and `KEY: value`, which its checks would not see). It
   replaces the web build and resources only after the new image is loaded
   and the Supabase project pin agrees.
2. Once, on a server that has ever run edytlab-server from before a68bf2e
   (PR 1317, #1183, on main 23 Dec): delete the old shared recent-projects
   list. Older builds wrote every web user's renamed projects (name and
   server path) into one `$HOME/.edytlab/recents.json` in the home folder of
   the user that runs edytlab-server; since a68bf2e each user's list lives in
   their own `u/<id>/cfg/`. With the server stopped
   (`docker compose stop server`), run
   `sudo find /root /home -maxdepth 3 -path '*/.edytlab/recents.json'` and
   delete what it lists, then start it again. Done when that find prints
   nothing. In this kit's container the home folder (`/home/nonroot`) is on
   the read-only image, so the file could never be written there; the find
   matters for a host that ran edytlab-server some other way. Only on
   the server: the desktop app keeps its own list at the same path on a
   person's computer. Not needed on the Mumbai test server, which will be a
   new machine that never ran an older build; if a server ever is reused,
   note here the date the find printed nothing.
3. `https://<SITE_HOST>/healthz` answers 204.

## Updating images and packages

Check monthly, and within a week of a HIGH or CRITICAL advisory for Caddy,
Go, quic-go, glibc, OpenSSL, Docker or runc.

| What | Pinned in | Updates how |
|---|---|---|
| Caddy | `compose.yaml`, tag and index digest | by hand, below |
| Server's runtime base (distroless cc, Debian 13) | `Dockerfile`, digest | by hand, below; then rebuild and deploy |
| Rust toolchain | `rust-toolchain.toml` (the builder image follows it) | with the repo |
| Rust crates | `Cargo.lock` | the repo's Audit workflow (`cargo audit`) and Dependabot |
| ONNX Runtime | `Dockerfile`, by checksum (same pin as the desktop) | with the desktop's pin |
| Ubuntu packages, kernel | unattended-upgrades (daily, `provision.sh`) | automatic; a kernel update waits for a reboot: when `/var/run/reboot-required` exists, `sudo reboot` at a quiet hour (about a minute down) |
| Docker Engine, containerd, compose | Docker's apt repository, which unattended-upgrades leaves alone | `sudo apt-get update && sudo apt-get install --only-upgrade docker-ce docker-ce-cli containerd.io docker-compose-plugin`; Docker restarts and so do both containers (under a minute) |

Moving an image pin:
1. `docker buildx imagetools inspect <image>:<new tag>`: take the top
   `Digest` (the index), and check `linux/arm64` is among its platforms.
2. Scan it: `trivy image --severity HIGH,CRITICAL <image>:<tag>@<digest>`,
   and compare with the current pin.
3. Caddy: put `caddy:<tag>@<digest>` in `compose.yaml`, then run
   `logs/caddy-log-test.sh` (it tests the pinned image). Server base: put the
   digest in `Dockerfile` and rebuild.
4. `deploy.sh`. It recreates Caddy for a new image with the same 2-second
   allowance as for a new Caddyfile.

State on 23 Dec 2026 (Trivy 0.77, HIGH and CRITICAL): Caddy 2.10.2 had 126;
2.11.9, the newest release, has 22. Those are Alpine's busybox and OpenSSL
(Caddy's TLS is Go's own), and Go modules waiting on a Caddy release
(`golang.org/x/net`, `klauspost/compress`, `go-jose`). The server image on
Debian 13 has 1 (glibc, no fix yet); on Debian 12 it had 3.
Move Caddy to the first release built with Go 1.27.5 or later (`docker run
--rm caddy:<tag> caddy build-info | head -1` names the Go version); 2.11.9
is built with Go 1.27.3.

## Moving hosts (free host to OVH, or any other)

The move is a data copy plus a DNS change; downtime is the length of the
final copy (minutes for a few GB).

1. A day before: lower the record's TTL to 60 s. Provision the new host
   (steps 1 to 5 above), but **copy the old key file** to
   `/etc/edytlab/server.key` instead of keeping the newly generated one.
2. Warm copy while the old host still serves:
   `rsync -aHAX --numeric-ids old:/srv/edytlab/data/ new:/srv/edytlab/data/`
   (`rsync -e ssh` from one to the other, or through your machine).
3. On the old host: `docker compose stop server`. Run the same rsync again
   with `--delete`; it only sends what changed.
4. `deploy/deploy.sh <new host> <audience>`, then check `https://<new IP>/healthz`
   with `curl --resolve`.
5. Point the A record at the new host. Caddy gets a certificate on the
   first request (keep port 80 open for the challenge).
6. Keep the old host stopped, not deleted, for a week; then delete it.

Restoring from the backup instead of copying (old host gone), as root on
the new host, with `/etc/edytlab/backup.env` copied from your offline copy:

```sh
set -a; . /etc/edytlab/backup.env; set +a
o="-o s3.bucket-lookup=path -o s3.region=$AWS_DEFAULT_REGION"
restic $o snapshots                    # pick one; latest is the default
restic $o restore latest --target / --include /srv/edytlab/data
```

Run it as root so the files keep owner 65532. Then put the **old** key file
at `/etc/edytlab/server.key` (chmod 600, owner 65532).

**Before the server starts, delete again what was deleted since the
backup.** A restore brings back every account deleted after that snapshot,
and the server's record of deletions (`<data>/deleted/<id>`, kept 8 days)
may have gone with the old disk. Supabase is the record that counts:
deleting an account deletes its Supabase user first, and nothing on disk if
that fails. With Supabase restored first (a paused project answers
nothing):

```sh
deploy/restore/edytlab-forget-deleted.sh            # lists them, changes nothing
deploy/restore/edytlab-forget-deleted.sh --apply N  # N = the count it listed
```

A wrong, new or reset Supabase project would answer a whole, empty list
and make every account look deleted, so it also refuses when `SUPABASE_URL`
is not the project in `<data>/supabase-project` (written by `deploy.sh` on
the first deploy, restored with the data; `deploy.sh` also refuses a later
deploy to another project), when not one id on disk is in Supabase's list,
and when more than a quarter of the accounts on disk would go unless you
add `--many` after checking the list. With 1 to 3 accounts any one going
needs `--many`; a server whose only account was deleted is refused outright
(delete that folder by hand).

One case neither side can see: a deletion cut short by a crash leaves a
tombstone that still owes the Supabase delete (`<time> sign-in`, #1346);
the server finishes it on its next sweep. If the backup is older than that
tombstone, the restore loses it while the Supabase user still exists, so
the account comes back live. To narrow it, when the old data folder is
still readable (a broken server, not a lost disk), copy its tombstones over
the restored ones first, keeping any already there, as root, before running
the script above:

```sh
cp -a --update=none /old/data/deleted/. /srv/edytlab/data/deleted/
```

(`--update=none` never replaces an existing file; coreutils 9.3 or later,
Ubuntu 24.04 has 9.4. `-a` keeps owner 65532.)

It writes the server's own tombstone for each id Supabase no longer has and
drops its waitlist line; the server deletes their folders, usage and
staging at start with its usual deletion code. It changes nothing if the
server is running, Supabase is unreachable or gives anything but a whole
list (every page 200, ids that are user ids, the count matching
`X-Total-Count`), a name on disk is not a user id, or N differs. "Running"
is the same check as `deploy.sh`: any container that mounts the data folder. Then
continue from step 4. Previews, auditions and half-finished uploads are not backed up;
previews and auditions rebuild.

**A refused start after a restore or move means the wrong key file.** From
#1185's commit 9118037 the server opens every user's data key at start and
refuses to start when the key file opens none of them, naming the first
user; put back the key file they were sealed with. A missing key file, one
others can read, or one inside the data folder also stops it at start. One
damaged user file among good ones does not block the start; that user's
keys read as "could not be read" and the file is left untouched. Until that
commit is on main, sign in after a move and check that your own saved API
key still shows as saved. (From d664bc1 the server logs to stderr, which
Compose keeps: `docker compose logs server`.)

Drilled on 2026-12-22 against the combined server build (#1185 key store
included), two users, a local restic repository: back up, delete the data
folder, restore, start. Every file came back byte for byte; both users'
projects listed and opened; both users' sealed API keys opened with the
right key file, failed closed with a wrong one (same or different key id),
and opened again once the right one was back.

Drilled again on 2026-12-23 with this script against an S3 stand-in (moto)
and restic 0.16.4, the version Ubuntu 24.04 ships: back up, move the data
folder away, restore. Every backed-up file came back byte for byte with its
owner (65532) and mode; previews, auditions, uploads and staging were left
out as meant; the real server image started on the restored folder and
listed and opened the project. The same runs checked that the script refuses
a non-Oracle endpoint, a cap above the then maximum (18 GB), a backup that would pass the cap
(nothing sent), and a second run while one is going.

Drilled on 2026-12-23 with the real server image in Supabase mode against a
local Supabase stand-in: two users signed in, a third on the waitlist; back
up; delete one account through the app (and one waitlisted user at
Supabase); move the data folder away and restore. Started on the restored
folder, the server kept the deleted account's folder as a live account
(the gap). `edytlab-forget-deleted.sh` listed exactly those two, wrote two
tombstones (owner 65532, mode 600) and dropped the waitlist line; at start
the server removed the deleted account's folder, usage and staging, and
the other user's file matched its backup byte for byte. A second run found
nothing. It refused, changing nothing, on: the wrong N, a short page, an
HTTP 500, no `X-Total-Count`, an unreachable or non-Supabase URL, a wrong
or world-readable key, a folder name that is not a user id, and a running
server. Rechecked after the project guards: with 1, 2 or 3 accounts and
one deleted it refused without `--many` (1 of 1 refused even with it); 4
with one and 8 with two passed; 8 with three needed `--many`; a missing or
different pin, a reset project answering 0 users with a matching count,
and a `docker run` container on the data folder were refused; the real
server started with the pin file in its data folder. `deploy.sh`'s pin
step, run against a stand-in host: writes the pin when absent (644,
root); passes on the same pin; refuses, leaving the file as it was, on a
different pin, an empty pin, a directory or dangling link in its place, and
a failed ssh; a pin that appears between the read and the write is not
replaced (`set -C`).

## Oracle test server (free tier only)

`oracle/free_server.py` reads the account through its API key
(`~/.oci/config`, never in this repository) and prints what exists plus what
it would add, against the Always Free limits. It refuses if any total would
go over, and checks again before every create call. With `--create` it makes
one VCN, subnet, internet gateway, route table and security list (22, 80,
443/tcp, 443/udp) and one VM.Standard.A1.Flex: 2 OCPU, 12 GB, 150 GB boot
volume, Ubuntu 24.04 aarch64, one ephemeral public IPv4. No block volumes,
backups, reserved IPs or load balancers. When Mumbai has no free Arm
capacity it tries again every 15 minutes for up to 48 hours, with the same
free shape only, then stops.

Limits checked 22 Dec 2026 (account empty before): 2 of 2 OCPU, 12 of
12 GB, 150 of 200 GB storage, 0 of 5 backups, 1 of 2 VCNs; 10 TB a month
outbound.

Staying free has a cost: Oracle may reclaim an Always Free instance that is
idle for 7 days (95th-percentile CPU, network and memory all under 20%).
The docs don't say whether it is stopped or deleted; reports say stopped. A
quiet test server will look idle. The restic backup in Object Storage is
what we keep if it goes (it is in the same account, so it does not survive
losing the account). Never run fake load to avoid this.

## Free tier across every service (checked 22 Dec 2026, read only)

The owner's rule: stay inside the free tier on every service. "Now" was read live
where a connector allows it.

| Service | Plan now | Free limit | Expected for the private test | At the limit | Card or overage risk |
|---|---|---|---|---|---|
| Oracle Cloud (server) | Free Tier, trial ended, not upgraded (read by API) | 2 OCPU / 12 GB Arm, 200 GB block storage, 5 volume backups, 2 VCNs, 10 TB/month out, 20 GB Object Storage and 50,000 requests/month ([limits](https://docs.oracle.com/en-us/iaas/Content/FreeTier/resourceref.htm)) | 2 / 12 / 150 GB, 1 VCN, a few GB out | Creation refused; idle instance may be reclaimed after 7 days | Card on file for sign-up only: "will not be charged unless you upgrade" ([Free Tier](https://docs.oracle.com/iaas/Content/FreeTier/freetier.htm)). Never upgrade. |
| Supabase (sign-in) | Free (org read live; project `edytlab`, London) | 50,000 MAU, 500 MB database, 5 GB egress, 2 free projects; paused after 1 week idle ([billing](https://supabase.com/docs/guides/platform/billing-on-supabase), [pricing](https://supabase.com/pricing)) | A few users | Grace period, then restrictions (paused, read-only, 402s); no Free-plan overage is described ([FAQ](https://supabase.com/docs/guides/platform/billing-faq)) | None on Free. Both free project slots in the organisation are used. |
| Resend (sign-in mail) | Free (domain mail.edytlab.com) | 100 emails/day, 3,000/month, 3 domains ([quotas](https://resend.com/docs/knowledge-base/account-quotas-and-limits)) | Tens a day | Send refused with 429; not queued | Overage only exists on paid plans |
| Cloudflare DNS | Free Website on edytlab.com (read live) | DNS has no usage charge on the Free plan | One A record | n/a | None for DNS |
| Cloudflare R2 (not used: backups go to Oracle Object Storage) | Not enabled (API: R2 not on the account) | 10 GB-month, 1M Class A, 10M Class B, free egress ([pricing](https://developers.cloudflare.com/r2/pricing/)) | Under 1 GB | Billed monthly for usage past the free tier ([get started](https://developers.cloudflare.com/r2/get-started/)) | **Turning it on is a checkout with billing, and usage past the free tier is charged.** Don't enable it without the owner's yes; see the backup choice below. |
| Vercel (website) | Hobby (team, read live; project edytlab-desktop) | 100 GB transfer, 1M function calls, 5K image transforms a month ([fair use](https://vercel.com/docs/limits/fair-use-guidelines)) | Unchanged by the test | Hobby team paused, stays paused until restored | None on Hobby. Hobby's terms for commercial use not checked here. |
| GitHub (Actions, releases) | Public repository (read live); account plan and payment method not readable from here | Standard runners free on public repositories; 500 MB artifacts, 10 GB cache ([Actions billing](https://docs.github.com/en/billing/concepts/product-billing/github-actions)) | Unchanged | Without a payment method, use past the included amount is blocked | Storage overage is billed only with a payment method; check github.com/settings/billing by hand |
| Cloudflare Workers (uptime check, not yet on) | Free (no Workers on the account, read live 23 Dec) | 100,000 requests/day, 5 Cron Triggers, KV 100,000 reads and 1,000 writes a day ([limits](https://developers.cloudflare.com/workers/platform/limits/), [KV](https://developers.cloudflare.com/kv/platform/pricing/)) | 288 runs a day, a few KV writes | Requests past the limit fail (Error 1027); KV operations fail | None on Free; the Paid plan is a separate $5/month subscription, never turned on here |
| Monitoring | Uptime Worker above; nothing else | n/a | n/a | n/a | Sentry and PostHog are connected to the project but not used by the server |
| Domain edytlab.com | Paid yearly registration | n/a | n/a | n/a | Not a free service; renewal is outside this check |

Free-plan terms (official pages, 22 Dec):

- **Vercel Hobby:** "You shall only use the Services under a Hobby plan for
  your personal or non-commercial use" ([terms](https://vercel.com/legal/terms), section 4). The
  terms don't define commercial use. The site markets a free app today; once
  hosted edytlab charges, the site promotes a paid service, which reads as
  commercial. Move the site to a plan that allows it, or another host,
  before charging.
- **Oracle Always Free:** one free account per person; accounts idle 30 days
  may be suspended; no ban on production or serving others, though Oracle
  points production at paid resources ([FAQ](https://www.oracle.com/cloud/free/faq/)).
- **Supabase:** no Free-plan-only restriction in the terms ([terms](https://supabase.com/terms)).
- **Resend:** no commercial-use restriction on the free tier; free accounts
  need no billing details; Resend may change free limits ([terms](https://resend.com/legal/terms-of-service), section 6).

Backups need an off-server target that cannot charge. Options: Oracle Object
Storage in the same free account (20 GB, can't be charged, but the same
account as the server); Cloudflare R2 (needs billing turned on); or none
during the private test. The owner chose Oracle Object Storage in the same free
account (22 Dec); `backup/edytlab-backup.sh` uses it (Backups, below).

**Supabase pause (free plan, 7 idle days; #1341).** No step in this kit: a
weekly scheduled check, approved by the owner, queries the `edytlab` project
every Monday at 10:17 London time (first run 28 December 2026). Whether
that query counts as activity for Supabase is not documented. If Supabase ever sends a pause-warning email, move
that check to daily.

## Changing Supabase project

The accounts on disk belong to one Supabase project: a user's folder is
named by their id there, and another project gives every person a new id.
`deploy.sh` pins the project in `<data>/supabase-project` on the first
deploy and refuses a deploy that names another, and refuses an empty or
unreadable pin rather than replace it. To move on purpose:

1. Tell the users, and let them export what they want to keep; then delete
   the old accounts (each through the app, or their folders by hand with
   the server stopped). Their data cannot follow them: in the new project
   they are new people with new ids.
2. With the server stopped, delete `<data>/supabase-project` by hand.
3. Put the new `SUPABASE_URL` (and its keys) in `.env` and deploy; the
   deploy writes the new pin.

Backups taken before the move still name the old project in their pin, so
`restore/edytlab-forget-deleted.sh` refuses them against the new one, as it
should: those accounts are not in it.

## Backups

Oracle's Always Free limits for an account that is not upgraded: 20 GB of
Standard, Infrequent Access and Archive data together, and 50,000 Object
Storage API requests a month
([limits](https://docs.oracle.com/en-us/iaas/Content/FreeTier/resourceref.htm)).
Oracle charges nothing unless the account is upgraded; never upgrade it.
The script adds its own stop: before each backup it adds what the bucket
holds, what tonight would add (an over-estimate: restic 0.16 counts it
before compression), 2% and 2 GB of room for the next prune; past
`BACKUP_MAX_GB` (default 15, at most 17) it sends nothing, says why, fails
the unit, and the alert fires. At that point the private test has outgrown
free backups: 15 GB is about three users at the 5 GiB quota if their audio
does not compress, so public opening needs a bigger target (a choice for
the owner, with its cost).

Nothing is kept past 30 days, because deleting an account is immediate:
every night the script forgets each snapshot taken more than 29 days ago
(by the clock, so failed nights cannot keep old ones) and prunes with
`--max-unused 0`, so the forgotten data leaves the bucket that night. A
dry-run prune afterwards must find nothing left; if the 2 GB repack cap
left some, the run fails and the alert fires. Drilled 23 Dec against the
stand-in with snapshots dated 40, 35, 31, 28, 10 and 1 days back and a 5 MB
file only in the oldest three: those three went, the file's data left the
repository (7.4 to 2.7 MiB), the 28-day one stayed.

Requests, measured against the stand-in: a nightly run with its prune took
82 (109 on a night that forgets and repacks), a Sunday adds the 5% read-back
(about 45), plus about one per 16 MiB of new data. A month is roughly 2,700
plus the first upload (about 1,000 for 15 GB): under a tenth of 50,000. What Oracle does past either limit on a
free account is not written; its page says uploads work "until you reach
your Always Free usage limits" [Likely: refused, not billed].

Setting it up (the owner, in the Oracle console, once the server exists):

1. Storage, Buckets, Create bucket in the root compartment: name
   `edytlab-backups`, Standard tier, auto-tiering off, versioning off,
   no object events, no replication, private. (Buckets made through the S3
   API land in the root compartment too.)
2. A user that can touch only that bucket, so a key stolen from the
   server cannot read or delete anything else in the account. Identity,
   Domains, Default domain (the account's free domain: identity domains of
   the Free type have no meters, up to 2,000 users,
   [docs](https://docs.oracle.com/en-us/iaas/Content/Identity/sku/overview.htm)):
   create group `edytlab-backup` and user `edytlab-backup` in it, with no
   console password. Then a policy in the root compartment:
   ```
   Allow group edytlab-backup to read buckets in tenancy where target.bucket.name='edytlab-backups'
   Allow group edytlab-backup to manage objects in tenancy where target.bucket.name='edytlab-backups'
   ```
   (`read buckets` covers the HEAD restic sends; `manage objects` covers
   put, get, list, delete and multipart,
   [policy reference](https://docs.oracle.com/en-us/iaas/Content/Identity/Reference/objectstoragepolicyreference.htm).)
   On that user: Customer secret keys, Generate (a user may hold two,
   [docs](https://docs.oracle.com/en-us/iaas/Content/Identity/Tasks/managingcredentials.htm)).
   Copy the access key and secret into `/etc/edytlab/backup.env` on the
   server only (root:root, chmod 600; the script refuses anything else).
   Your own user's keys never go on the server. [Likely: an administrator
   can generate the key for another user from its page; if the console
   offers only "my profile", sign in once as that user to make it.]
3. Tenancy details: the Object Storage namespace goes into
   `RESTIC_REPOSITORY` (`s3:https://<namespace>.compat.objectstorage.ap-mumbai-1.oci.customer-oci.com/edytlab-backups`).
   Keep the namespace out of the repository and issues.
4. `systemctl enable --now edytlab-backup.timer`, then
   `systemctl start edytlab-backup.service` and `journalctl -u edytlab-backup`:
   done when it says "bucket at about ... of the 15 GB cap".

## Alerts

`alert/edytlab-alert.sh` checks the data disk every 15 minutes and alerts at
50% full, using the server's own sum (`admission.rs`: total minus the space
available to non-root, over total), before `--disk-high-water` (60%)
stops new accounts and writes. The mark is 60, not the server's 85, because
quota counts are checked before a write lands, so one user can pass the
5 GiB quota once by an estimated 2 to 3 GB (security review, 23 Dec), and
what is left above the mark must hold that for every user writing at once:
20 open workspaces at 3 GB is 60 GB, 40% of a 150 GB disk. `deploy.sh`
refuses a mark that leaves less. So on the 150 GB disk the mark, not the
quota, stops writes once about 16 users have full storage (60% of 150 GB is
90 GB, 16.8 times 5 GiB, less whatever images and logs take): past that,
writes are refused for everyone until space is freed or the disk grows. A failed backup (including the cap stop)
alerts through `OnFailure=`; the alert says which unit failed, its exit
status and `journalctl -u <unit>`, never log lines, which can name users'
files. Each alert goes to the journal at priority err
(`journalctl -p err -t edytlab-alert`) and into `/run/motd.d`, shown at the
next SSH login [Likely: Ubuntu's pam_motd reads it]. With
`/etc/edytlab/alert.env` (a Resend key with sending access to
mail.edytlab.com only, a from address there, and your address) it also
mails, at most once a day per alert; Resend's free plan already sends the
sign-in mail. Without that file nothing leaves the server. Tested 23 Dec
against a stand-in for Resend: fires, mails once a day, clears below the
mark, fires again, and never sends an empty mail from a broken file. The
script refuses an `alert.env` not owned by root or readable by others, and
passes the Resend key to curl through a file, not its command line (which
any local user can read in `ps`).

## Uptime check (outside the server)

The alerts above run on the server, so they cannot report the server itself
being off, unreachable or hung. `uptime/` is a Cloudflare Worker on a Cron
Trigger that fetches `https://<SITE_HOST>/healthz` every 5 minutes from
Cloudflare's network. After 2 failed checks in a row (refused, any answer
but 204, or no answer in 10 s) it mails "not answering" once through Resend,
and mails "back up" at the first good check. A mail Resend refuses is tried
again at the next check. The mail names the host, what failed and when; no
user, path or log line.

Free plan cost: one of the account's 5 Cron Triggers, 288 runs a day (of
100,000 requests), one KV read a run (of 100,000 a day) and a KV write only
when the state changes (of 1,000 a day), at most 2 mails per outage (of
Resend's 100 a day). No route and no workers.dev URL: nothing can call it.
Cloudflare health checks would do the same but need the Pro plan. A
scheduled GitHub workflow is free too, but GitHub may delay or drop
scheduled runs, and would need the address as a repository secret.

Test locally (no account; needs Docker, Node and an `edytlab-server`
image): `SERVER_IMAGE=edytlab-server:<tag> bash uptime/uptime-test.sh` from
`deploy/`. It runs the Worker in wrangler's local runtime against a real
server, with a stand-in for Resend, through: up, one failure (no mail), two
(mail), more (no mail), back (mail), refused port, HTTP 502, a server that
never answers, and a mail Resend refuses then accepts. 18 checks, passed
23 Dec.

Switching it on needs the owner's OK (it is a new Worker on the account),
once the server has its address:

1. `cd deploy/uptime && npx wrangler@4.177.0 login`, then
   `npx wrangler kv namespace create edytlab-uptime` and put the id it
   prints in `wrangler.jsonc` (keep that edit out of the repository; the id
   names nothing personal, but it is the account's).
2. Set the four secrets, so no address is ever in a file:
   `npx wrangler secret put HEALTH_URL` (`https://<SITE_HOST>/healthz`),
   `ALERT_FROM` (an address on mail.edytlab.com), `ALERT_TO` (the owner's)
   and `RESEND_API_KEY`: a key of its own, sending access to mail.edytlab.com
   only, not the server's alert key. The Worker sends it only to
   api.resend.com, a constant in `worker.js`.
3. `npx wrangler deploy`. Then stop the server for 11 minutes
   (`sudo docker compose stop server`), check the mail arrives, start it
   again, and check the "back up" mail.

To switch it off: `npx wrangler delete edytlab-uptime`.

## Logs

Nothing on the server is logged for longer than 30 days (the owner, 23 Dec 2026, the same as
backups). Every log goes to one store, the systemd journal:

- the server and Caddy, through Docker's journald driver (compose
  `logging:`, and `/etc/docker/daemon.json` for any other container).
  These logs outlive a deploy, which recreates the containers.
  `docker compose logs server` and `journalctl -t edytlab-server` both read them;
- the backup, alert and log units, sshd (logins, with IP addresses), the
  firewall (ufw's blocked packets, with IP addresses) and the kernel.

provision.sh removes rsyslog and its files. It would keep second copies
(`syslog`, `auth.log`, `ufw.log`) for up to five weeks (weekly, 4 kept).
The login records in `/var/log/wtmp` and `btmp` (Ubuntu rotates them
monthly, so up to two months) and `/var/log/lastlog` hold IP addresses too.

`edytlab-logs.timer` runs `logs/edytlab-logs.sh` daily. The script rotates the journal and
deletes journal files whose newest line is over 28 days old. It drops login records
older than 28 days and clears older last-login entries. The journal writes
one file a day (`MaxFileSec=1day`), and the script runs once a day, so the
oldest line on disk is at most 30 days old. That holds on a quiet server too,
because the script works by the clock, not by how much is logged.
`SystemMaxUse=1G` caps the journal. A busy month deletes its oldest lines earlier,
and logs cannot fill the disk. The containers' lines are rate-limited at the
journal (`logs/docker-log-limit.conf`). The server limits sign-in tries to 20 a
minute per address and logs nothing past that. The journal limit is the second
line of defence. Measured: from a flood of 5,000 lines on each of stdout and
stderr, 51 and 52 were kept per 10 minutes, at about 850 bytes each on disk.
So the containers add about 380 MB a month at most, and cannot by themselves push
30 days of sshd and firewall records out of the 1 GB journal. sshd and the
firewall are not limited this way. A busy attacker could fill the journal with
their lines alone, which is what the first-day check (First bring-up, step 8)
and the 500 MB alert are for. The
disk timer also alerts when the journal passes 500 MB (`ALERT_JOURNAL_MB`).
Giving the containers their own journal namespace would separate them fully.
Docker's journald driver cannot write to a namespace, so the kit uses the
rate limit instead. provision.sh makes `/var/log` root:root 755 (Ubuntu ships
it root:syslog 775 for rsyslog), so only root can put a file or link where
the clean-up writes.

What the logs hold: the server logs startup, sign-in refusals and idle
evictions with a user id, and errors, which can name a `u/<id>/` path.
Caddy has no access log (its Caddyfile says why), so it logs only its own
warnings and errors. Left alone, those print the whole request, for example
"aborting with incomplete response" when a client leaves mid-response. That
request holds the client address, browser, Referer and the URL with its query,
which carries file paths with user ids and Supabase's one-time `?code=`. The
Caddyfile's `log default` filter deletes the request object and masks every
address in the error text, with or without a port (an HTTP/1.1 client that
leaves shows as `write tcp <caddy>-><client>`). One default logger covers the
check site too.
Caddy cannot filter the message text itself. In every case tested it held
only Caddy's and the upstream's internal addresses. Garbage and plain HTTP on
the TLS port logged nothing at Caddy's default level. `logs/caddy-log-test.sh` proves all of
this on the real Caddy image:
- a client leaving mid-response over HTTP/1.1, HTTP/2 and HTTP/3 (the
  HTTP/3 client, `logs/h3-drop.py`, needs `aioquic`: give a Python that has it
  as `H3_PYTHON`);
- an upload cut off, and an oversized body;
- garbage and plain HTTP on the TLS port, and the port-80 redirect;
- an upstream that is down.

None of them leaves a client address, user id, query, browser or Referer in the
log. Without the filter it finds them (on Caddy 2.11.9, the HTTP/1.1 and
HTTP/2 drops and the upstream that is down; that version logs nothing for a
cancelled HTTP/3 request or a cut-off upload). `deploy.sh` asks the running
Caddy's admin API for the loaded filter and refuses without it, or when Caddy
has logged any request field since it started (the admin API's own lines
aside). A running Caddy keeps the Caddyfile it started with, even after
`caddy reload`, so `deploy.sh` recreates Caddy whenever the Caddyfile or a
site changed. That costs about 2 seconds without the site (Caddy waits at most
2 s for open requests); open pages lose their event stream and reconnect about
3 seconds later (tested 23 Dec, upgrading from the previous kit).

None of this is in the backups: they hold `DATA_DIR` only, and the server
writes no log file there. When the server moves or closes, deleting the
Oracle instance and its boot volume deletes the journal with it.

Tested 23 Dec on Ubuntu 24.04 (systemd 255) with systemd running:
- Journal files with lines 40, 31, 29, 27, 10 and 1 days old: after a run, 27, 10 and 1 remain. The
  script's own vacuum deletes the old files even with the journald limits
  taken out.
- Login records 50, 40, 35, 29, 27 and 1 days old: 27 and 1 remain, with owner and
  mode kept. A gzipped `wtmp.1.gz` (45, 33, 20 days) keeps only its 20-day entry and stays
  gzipped.
- A 40-day-old last login was cleared and a 2-day-old one kept.

## Moving to a UK host before public launch

Mumbai is for the private test only (the owner, 22 Dec: "Mumbai for the test,
UK before launch"). Before public sign-up opens, move to a UK host with
"Moving hosts" above: the data folder, the key file and the Supabase project
stay the same, so it is a data copy and a DNS change. The UK host is not
chosen yet (OVH VPS-3 UK was the paid option, about $16 a month). The
privacy notice names India while the server is in Mumbai.

## Per host

| Host | Arch | `MEM_LIMIT` | Notes |
|---|---|---|---|
| Oracle Cloud A1, Mumbai (`ap-mumbai-1`, the account's home region), Always Free, **not upgraded** | arm64 | `10g` | The private test host (the owner, 22 Dec). Create it with `oracle/free_server.py` (below), never by hand with other sizes. Free compute runs only in the home region, which can't be changed. Never upgrade the account: Oracle's docs say the card is not charged unless the account is upgraded. |
| AWS m7i-flex.large (8 GiB) | amd64 | `6500m` | gp3 volume; one public IPv4. Free-plan credits run out in about two months at this size. |
| OVH VPS-3 (6 vCores / 12 GB / 100 GB) | amd64 | `10g` | Turn on daily automated backups (£1.15/mo) in addition to the restic backup. |
