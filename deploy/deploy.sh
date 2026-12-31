#!/usr/bin/env bash
# Build the image for the host's architecture and start it there, over SSH.
# No registry: the image is streamed with `docker save | ssh docker load`.
#
#   deploy/deploy.sh <ssh-host> owner|testers|public [arm64|amd64]
#
# The second argument says who may sign in to this build, and decides which
# security pieces the commit must already contain (security review):
#   owner    only the owner: the web server must come with its allow list (1182).
#   testers  a private test for a few people: also the agent's file guard
#            (#1191) and the API-key store (#1185).
#   public   open sign-up: the same as testers here; opening sign-up to the
#            public also needs the owner's own OK, asked separately.
#
# Run from the repository root, on the commit you want live. The host must
# have been prepared with deploy/provision.sh once.
set -euo pipefail
usage="usage: deploy/deploy.sh <ssh-host> owner|testers|public [arm64|amd64]"
host=${1:?$usage}
audience=${2:?$usage}
arch=${3:-$(ssh "$host" 'dpkg --print-architecture')}

# --- refuse a build that is missing what its audience needs -------------
# Checked on the committed tree (HEAD), the same tree the image is built from.
has() { git cat-file -e "HEAD:$1" 2>/dev/null; }
refuse() { echo "deploy refused: $1" >&2; exit 1; }
# The checks read HEAD, but the image and the web build are made from the
# working tree, so the two must be the same tree.
[ -z "$(git status --porcelain)" ] \
  || refuse "the working tree has changes or untracked files; commit or stash them, so what is built is the commit checked here."
if has crates/web-server/Cargo.toml; then
  has crates/web-server/src/policy.rs && has crates/web-server/tests/web_policy.rs \
    || refuse "this commit has the web server (1170) but not its allow list (1182: crates/web-server/src/policy.rs). Never deploy one without the other."
fi
case "$audience" in
  owner) ;;
  testers|public)
    has crates/app-core/tests/web_tools_confined.rs \
      || refuse "anyone but the owner signing in needs the agent's file guard (#1191: crates/app-core/tests/web_tools_confined.rs)."
    has crates/web-server/src/secrets/mod.rs \
      || refuse "anyone but the owner signing in needs the API-key store (#1185: crates/web-server/src/secrets/mod.rs, --secrets-key-file)."
    # Security review, 22 Dec: one chat request could crash the server,
    # because some edits had no size limit. The limits and the shared audio
    # budget are PR 1324 (9a99edb); PR 1325 fixes what its review found on a
    # server short of memory (a full budget read as another error, so part of
    # a stereo track could be silenced in the wrong place). Both, or owner only.
    has crates/tools/src/output_size.rs && has crates/tools/src/audio_budget.rs \
      || refuse "anyone but the owner signing in needs the edit size limits and the audio budget (PR 1324: crates/tools/src/output_size.rs). Use 'owner'."
    git grep -q 'pub fn decode_refused' HEAD -- crates/tools/src/audio_budget.rs \
      || refuse "anyone but the owner signing in needs PR 1325's fixes to the audio budget (crates/tools/src/audio_budget.rs: decode_refused). Use 'owner'."
    ;;
  *) refuse "$usage" ;;
esac

# The server refuses to start on an empty or readable-by-others Supabase
# secret key file (account deletion, #1195); say so before restarting.
ssh "$host" "sudo test -s /etc/edytlab/supabase-secret.key && [ \$(sudo stat -c %a /etc/edytlab/supabase-secret.key) = 600 ]" \
  || refuse "paste the Supabase secret key into $host:/etc/edytlab/supabase-secret.key (chmod 600); the server will not start without it."

# Bot check (Turnstile, PR 1310) on its own origin, check.<domain>; off while
# CHECK_HOST is empty. Change CHECK_HOST only through this script: it builds
# the check page, installs or removes Caddy's site for it, and compose turns
# the same value into --frame-src.
env_val() { ssh "$host" "grep -s ^$1= /srv/edytlab/app/.env | tail -1 | cut -d= -f2-"; }
# Compose also reads `export KEY=`, `KEY = value`, `KEY: value` and keys
# after spaces, which the checks below (which read ^KEY=) would not see: a
# limit of 0 written so would pass them. Refuse every line that is not
# KEY=value, a comment or blank. Only line numbers are shown: values can be
# secrets.
loose=$(ssh "$host" "grep -snvE '^([A-Za-z_][A-Za-z0-9_]*=.*|[[:space:]]*(#.*)?)\$' /srv/edytlab/app/.env | cut -d: -f1 | tr '\n' ' '" || true)
[ -z "$loose" ] \
  || refuse "$host:/srv/edytlab/app/.env has lines that are not KEY=value (line $loose); write each as KEY=value with no spaces or 'export', so these checks read what compose reads."
site_host=$(env_val SITE_HOST)
check_host=$(env_val CHECK_HOST)
[ -n "$site_host" ] || refuse "set SITE_HOST in $host:/srv/edytlab/app/.env."
if [ -n "$check_host" ]; then
  has apps/desktop/vite.check.config.ts \
    || refuse "CHECK_HOST is set but this commit has no bot-check page (PR 1310: apps/desktop/vite.check.config.ts)."
  [[ "$check_host" =~ ^[A-Za-z0-9.-]+$ ]] \
    || refuse "CHECK_HOST must be a bare host name such as check.edytlab.com (no scheme, port or path)."
  [ "${check_host,,}" != "${site_host,,}" ] \
    || refuse "CHECK_HOST must not be SITE_HOST: Turnstile never runs on the app's origin."
  turnstile_key=$(env_val TURNSTILE_SITE_KEY)
  [ -n "$turnstile_key" ] \
    || refuse "CHECK_HOST is set; set TURNSTILE_SITE_KEY (the widget's public site key) in $host:/srv/edytlab/app/.env too."
fi

# The server sizes its audio budget and stem-split check from the
# container's cgroup v2 memory.max; on cgroup v1 it can't see mem_limit and
# falls back to the whole machine's memory (seen on a v1 Docker host, 23 Dec).
# Ubuntu 24.04 uses v2; refuse anything else.
[ "$(ssh "$host" 'stat -fc %T /sys/fs/cgroup')" = cgroup2fs ] \
  || refuse "$host does not use cgroup v2 (/sys/fs/cgroup is not cgroup2fs): the server could not see its memory limit."
# Logs are kept 30 days at most (README, Logs): the daily deletion must be on
# and rsyslog's longer-lived copies gone before the server logs anything.
ssh "$host" 'systemctl is-enabled --quiet edytlab-logs.timer && ! dpkg -s rsyslog >/dev/null 2>&1' \
  || refuse "$host lacks the 30-day log deletion (edytlab-logs.timer) or still has rsyslog: run provision.sh again."

# Room past the disk mark. Quota counts are checked before a write lands, so
# one user can pass the 5 GiB quota once by an estimated 2 to 3 GB (security
# review, 23 Dec). Past --disk-high-water the server refuses every write, so
# what is left above the mark must hold that overshoot for every user who
# can be writing at once: one per open workspace (--max-workspaces, the
# server's default 20, not set in compose).
mark=$(env_val DISK_HIGH_WATER); mark=${mark:-60}
data_dir=$(env_val DATA_DIR); data_dir=${data_dir:-/srv/edytlab/data}
# Goes into commands run on the host as root: a plain absolute path only.
[[ "$data_dir" =~ ^/[A-Za-z0-9._/-]+$ ]] \
  || refuse "DATA_DIR=$data_dir on $host must be a plain absolute path (letters, digits, . _ - /)."
disk_bytes=$(ssh "$host" "df -B1 --output=size '$data_dir' | tail -1" | tr -d ' ')
case "$mark$disk_bytes" in ''|*[!0-9]*) refuse "could not read DISK_HIGH_WATER or the size of $data_dir" ;; esac
# 100 turns the disk mark off (the server's admission check skips it at 100
# or more); 10# reads "060" as decimal.
[ $(( 10#$mark )) -lt 100 ] \
  || refuse "DISK_HIGH_WATER=$mark on $host turns the disk mark off (100 or more is off). Use a mark below 100 (the default is 60)."
over=$(( 20 * 3000000000 ))
[ $(( disk_bytes / 100 * (100 - mark) )) -ge "$over" ] \
  || refuse "DISK_HIGH_WATER=$mark leaves $(( disk_bytes / 100 * (100 - mark) / 1000000000 )) GB above the mark on $data_dir; 20 workspaces each passing the quota once by 3 GB need $(( over / 1000000000 )) GB. Lower DISK_HIGH_WATER in .env."
# One user's share of the audio budget while another holds any: 100 lets one
# user take the whole budget, which is the same as no share at all.
user_share=$(env_val AUDIO_MEMORY_USER_PERCENT); user_share=${user_share:-50}
case "$user_share" in ''|*[!0-9]*) refuse "AUDIO_MEMORY_USER_PERCENT=$user_share on $host is not a whole number." ;; esac
[ $(( 10#$user_share )) -ge 1 ] && [ $(( 10#$user_share )) -le 99 ] \
  || refuse "AUDIO_MEMORY_USER_PERCENT=$user_share on $host is outside 1-99 (100 turns the per-user share off; the default is 50)."
mem_limit=$(env_val MEM_LIMIT)
# Digits only before the unit: the value goes into shell arithmetic, which
# would run a command written into it.
[[ "$mem_limit" =~ ^[1-9][0-9]{0,6}[gGmM]$ ]] \
  || refuse "set MEM_LIMIT in $host:/srv/edytlab/app/.env as <n>g or <n>m (README, Per host)."
case "$mem_limit" in
  *[gG]) mem_mib=$(( ${mem_limit%[gG]} * 1024 )) ;;
  *[mM]) mem_mib=${mem_limit%[mM]} ;;
  *) refuse "set MEM_LIMIT in $host:/srv/edytlab/app/.env as <n>g or <n>m (README, Per host)." ;;
esac

# A daily limit of 0 turns that limit off (the server's per_day: 0 is no
# limit), so refuse it for every daily limit compose passes: render time
# (#1376), the three AI tools, import time (#1286), editing time and
# downloads (#1389: every byte of a project download or an export leaves the
# server, and the host's free egress pays for it). Any spelling of 0 ("00"
# parses as 0 too), so a value is a whole number from 1; unset is fine,
# compose's default applies.
for var in RENDER_MINUTES_PER_DAY STEMS_MINUTES_PER_DAY TRANSCRIBE_MINUTES_PER_DAY DIARIZE_MINUTES_PER_DAY \
           IMPORT_MINUTES_PER_DAY EDIT_MINUTES_PER_DAY DOWNLOAD_GIB_PER_DAY SERVER_DOWNLOAD_GB_PER_DAY; do
  val=$(ssh "$host" "grep -s ^$var= /srv/edytlab/app/.env | cut -d= -f2")
  case "$val" in
    "" | [1-9] | [1-9]*[0-9]) case "$val" in *[!0-9]*) ok=no ;; *) ok=yes ;; esac ;;
    *) ok=no ;;
  esac
  [ "$ok" = yes ] || refuse "$var=$val on $host: set a whole number from 1 (0 turns the limit off; README, Flags)."
done

# The web app: built for the HTTP transport, with no source maps, against
# the host's Supabase project (both values are public: the project URL and
# its publishable key, read from the host's .env).
supa_url=$(ssh "$host" "grep -s ^SUPABASE_URL= /srv/edytlab/app/.env | cut -d= -f2-")
supa_key=$(ssh "$host" "grep -s ^SUPABASE_PUBLISHABLE_KEY= /srv/edytlab/app/.env | cut -d= -f2-")
[ -n "$supa_url" ] && [ -n "$supa_key" ] \
  || refuse "set SUPABASE_URL and SUPABASE_PUBLISHABLE_KEY in $host:/srv/edytlab/app/.env; the web build needs both."
case "$supa_key" in sb_secret_*) refuse "SUPABASE_PUBLISHABLE_KEY on $host is a secret key; use the publishable one." ;; esac
# Public sign-up needs the bot check on both sides (security review, 23 Dec):
# our check page deployed (CHECK_HOST) and CAPTCHA enforced by Supabase.
# Supabase's own check runs before any other on the sign-in endpoint
# (supabase/auth: /otp is With(api.verifyCaptcha)), so a deliberately invalid
# address with no token answers "captcha_failed" when CAPTCHA is on, and an
# invalid-address error when it is off. No mail is sent either way and no
# secret is needed. Order: deploy with CHECK_HOST as 'testers', test, turn
# CAPTCHA on in Supabase, then deploy 'public' (README, Bot check).
if [ "$audience" = public ]; then
  [ -n "$check_host" ] \
    || refuse "public sign-up needs the bot check: set CHECK_HOST and TURNSTILE_SITE_KEY in $host:/srv/edytlab/app/.env and deploy as 'testers' first (README, Bot check)."
  probe=$(curl -sS --max-time 20 -X POST "$supa_url/auth/v1/otp" \
    -H "apikey: $supa_key" -H 'Content-Type: application/json' \
    -d '{"email":"captcha-probe.invalid"}' || true)
  case "$probe" in
    *'"error_code":"captcha_failed"'*|*'captcha protection: request disallowed'*) echo "bot check: Supabase refuses a sign-in request without a CAPTCHA token" ;;
    *) refuse "Supabase does not enforce CAPTCHA (a sign-in request without a token got: ${probe:0:200}). Turn on Turnstile in Supabase (Authentication, Bot and Abuse Protection) after testing the check page, then deploy 'public' again." ;;
  esac
fi
rm -rf apps/desktop/dist apps/desktop/dist-check
bot_check_origin=${check_host:+https://$check_host}
( cd apps/desktop && VITE_EDYTLAB_TRANSPORT=http VITE_SUPABASE_URL="$supa_url" \
    VITE_SUPABASE_PUBLISHABLE_KEY="$supa_key" VITE_BOT_CHECK_ORIGIN="$bot_check_origin" \
    pnpm exec vite build --sourcemap false )
if [ -n "$(find apps/desktop/dist -name '*.map' -print -quit)" ] \
   || grep -rqs 'sourceMappingURL' apps/desktop/dist; then
  refuse "the web build contains source maps (apps/desktop/dist)."
fi
# The bot-check page, built on its own; never copied into the web folder.
if [ -n "$check_host" ]; then
  ( cd apps/desktop && VITE_TURNSTILE_SITE_KEY="$turnstile_key" \
      VITE_APP_ORIGIN="https://$site_host" pnpm exec vite build -c vite.check.config.ts )
  if [ -n "$(find apps/desktop/dist-check -name '*.map' -print -quit)" ] \
     || grep -rqs 'sourceMappingURL' apps/desktop/dist-check; then
    refuse "the bot-check build contains source maps (apps/desktop/dist-check)."
  fi
fi

# Operator folders, owned by root and read-only to the server user: the web
# build (--web-root) and the resources every user's templates, notices and
# bundled skills come from (--resources-dir, --bundled-skills).
stage=$(mktemp -d); trap 'rm -rf "$stage"' EXIT
mkdir -p "$stage/resources/licenses"
cp -R apps/desktop/src-tauri/resources/templates "$stage/resources/templates"
cp -R apps/desktop/src-tauri/resources/skills "$stage/resources/skills"
cp apps/desktop/src-tauri/licenses/THIRD_PARTY_NOTICES.txt "$stage/resources/licenses/" 2>/dev/null || true
push_root() { # <local dir> <host dir>
  rsync -rlt --delete --chown=root:root --chmod=D755,F644 -e ssh \
    --rsync-path="sudo rsync" "$1/" "$host:$2/"
}

tag=$(git rev-parse --short=12 HEAD)
docker buildx build -f deploy/Dockerfile --platform "linux/$arch" \
  -t "edytlab-server:$tag" --load .
docker save "edytlab-server:$tag" | gzip -1 | ssh "$host" 'gunzip | sudo docker load'

# Pin the Supabase project the data belongs to (read by
# restore/edytlab-forget-deleted.sh after a restore): a later deploy to
# another project would make every account look deleted to it.
supa_ref=${supa_url#https://}; supa_ref=${supa_ref%%.supabase.co*}
[[ "$supa_ref" =~ ^[a-z0-9]+$ ]] \
  || refuse "SUPABASE_URL on $host must be https://<project ref>.supabase.co (got project ref '$supa_ref')."
pin_file="$data_dir/supabase-project"
pin_state=$(ssh "$host" "sudo sh -c 'if [ ! -e \"$pin_file\" ] && [ ! -L \"$pin_file\" ]; then echo ABSENT; elif [ -f \"$pin_file\" ] && v=\$(cat \"$pin_file\"); then printf \"PIN:%s\\n\" \"\$v\"; else echo UNREADABLE; fi'") \
  || refuse "could not read the project pin $pin_file on $host"
case "$pin_state" in
  ABSENT)
    # set -C: the write fails if the file appeared meanwhile, so an
    # existing pin is never replaced.
    ssh "$host" "sudo sh -c 'set -C; printf \"%s\\n\" \"$supa_ref\" > \"$pin_file\" && chmod 644 \"$pin_file\"'" \
      || refuse "could not write the project pin $pin_file on $host" ;;
  PIN:"$supa_ref") ;;
  PIN:) refuse "$pin_file is empty; put back the project ref these accounts are in (README, Changing Supabase project)." ;;
  PIN:*) refuse "SUPABASE_URL names project $supa_ref, but $data_dir belongs to ${pin_state#PIN:}. Accounts live in one project; fix .env, or see README, Changing Supabase project." ;;
  *) refuse "could not read the project pin $pin_file on $host (${pin_state:-no answer})" ;;
esac
# The operator folders are replaced only now, once the image is on the host
# and the project pin agrees: a refusal above leaves the running server's
# web build and resources as they were.
push_root apps/desktop/dist /srv/edytlab/web
push_root "$stage/resources" /srv/edytlab/resources
# The check page's folder: its build, or empty while the check is off.
mkdir -p "$stage/check"
[ -z "$check_host" ] || cp -R apps/desktop/dist-check/. "$stage/check/"
push_root "$stage/check" /srv/edytlab/check
# Check before starting: anything not owned by root, or writable by anyone
# but root, in these folders stops the deploy.
bad=$(ssh "$host" "sudo find /srv/edytlab/web /srv/edytlab/resources /srv/edytlab/check \\( ! -user root -o -perm /022 \\) -print | head -5")
[ -z "$bad" ] || refuse "operator folders must be root-owned and read-only to the server user; fix: $bad"
scp deploy/compose.yaml deploy/Caddyfile deploy/check.caddy "$host:/tmp/"
# Caddy's site for the check page exists exactly when CHECK_HOST is set
# (with CHECK_HOST empty the file would not parse, so Caddy would not start).
if [ -n "$check_host" ]; then
  sites="sudo install -m 644 /tmp/check.caddy /srv/edytlab/app/sites/check.caddy"
else
  sites="sudo rm -f /srv/edytlab/app/sites/check.caddy"
fi
# Compose recreates Caddy only when compose.yaml or the image changes, not
# when a mounted file does, and a running container keeps the old Caddyfile
# (install writes a new file; the mount holds the old one, so even
# `caddy reload` reads it). So Caddy goes first, on its own: recreated when
# the Caddyfile or a site changed, else brought up to date (a new image), each
# time giving the old one 2 s to finish (an older Caddyfile waits forever for
# open event streams, so Docker's default 10 s would decide). About 2.5 s
# without the site; open pages reconnect. Then the rest.
caddy_files="/srv/edytlab/app/Caddyfile /srv/edytlab/app/sites/*.caddy"
ssh "$host" "before=\$(cat $caddy_files 2>/dev/null | sha256sum) \
  && sudo install -m 644 /tmp/compose.yaml /tmp/Caddyfile /srv/edytlab/app/ \
  && sudo install -d -m 755 /srv/edytlab/app/sites && $sites \
  && after=\$(cat $caddy_files 2>/dev/null | sha256sum) \
  && cd /srv/edytlab/app \
  && sudo sed -i 's/^EDYTLAB_TAG=.*/EDYTLAB_TAG=$tag/' .env \
  && { grep -qx 'EDYTLAB_TAG=$tag' .env || { echo 'refusing: .env has no EDYTLAB_TAG= line, so compose would run the latest tag instead of $tag' >&2; false; }; } \
  && { if [ \"\$before\" = \"\$after\" ]; then recreate=; else recreate=--force-recreate; fi; } \
  && sudo docker compose up -d \$recreate --no-deps -t 2 caddy \
  && sudo docker compose up -d --remove-orphans \
  && sleep 3 && curl -fsS https://\$(grep ^SITE_HOST= .env | cut -d= -f2)/healthz && echo"
# One server process per data root: storage quota counts live in the
# process's memory, so two processes on one root would each allow their own
# overshoot. Compose stops the old container before it starts the new one
# (checked 23 Dec: no overlap) and container_name refuses a second copy of
# the service; `docker compose run server` would still start one, so check.
n=$(ssh "$host" "sudo docker ps -q --filter volume='$data_dir' | wc -l")
[ "$n" = 1 ] || refuse "$n running containers mount $data_dir; exactly one server may. Stop the extra ones (docker ps --filter volume=$data_dir)."
# Open-file limit (compose ulimits): read it from the running processes
# themselves, since a daemon default or an older compose file would win
# silently.
for svc in server caddy; do
  nofile=$(ssh "$host" "cd /srv/edytlab/app && sudo cat /proc/\$(sudo docker inspect -f '{{.State.Pid}}' \$(sudo docker compose ps -q $svc))/limits" \
    | awk '/^Max open files/ {print $4 "/" $5}' || true)
  [ "$nofile" = 65536/65536 ] || refuse "the $svc container's open-file limit is ${nofile:-unreadable} (soft/hard), not 65536/65536 from compose.yaml."
done
# A server that raises its own limit at start says what it got; one that
# prints no such line is older, and the /proc check above covers it.
server_started=$(ssh "$host" "cd /srv/edytlab/app && sudo docker inspect -f '{{.State.StartedAt}}' \$(sudo docker compose ps -q server)" || true)
case "$server_started" in
  20[0-9][0-9]-*) ;;
  *) refuse "could not read when the server started (got: ${server_started:-nothing})." ;;
esac
files_line=$(ssh "$host" "cd /srv/edytlab/app && sudo docker compose logs --no-log-prefix --since '$server_started' server" \
  | awk '/^edytlab-server: (may hold [0-9]+ files open at once|could not read the open-file limit)/ && !f { print; f = 1 }' || true)
case "$files_line" in
  '') ;;
  'edytlab-server: may hold 65536 files open at once') ;;
  *) refuse "the server reports \"${files_line#edytlab-server: }\", not 65536 open files from compose.yaml." ;;
esac
# --render-minutes-per-day counts render time from #1376; before that the
# same flag counted minutes of audio, so 20 would allow 20 minutes of audio.
# A server that does not print the render-time line is that older server.
render_min=$(env_val RENDER_MINUTES_PER_DAY); render_min=${render_min:-20}
case "$render_min" in
  # Refused above already; kept so this check never expects an unlimited line.
  0*) refuse "RENDER_MINUTES_PER_DAY=$render_min on $host turns the render limit off." ;;
  *[!0-9]*|'') refuse "RENDER_MINUTES_PER_DAY=$render_min on $host is not a whole number of minutes." ;;
  1) render_want='edytlab-server: each user may render for 1 minute a day (render time, not audio length)' ;;
  *) render_want="edytlab-server: each user may render for $render_min minutes a day (render time, not audio length)" ;;
esac
render_line=$(ssh "$host" "cd /srv/edytlab/app && sudo docker compose logs --no-log-prefix --since '$server_started' server" \
  | awk '/^edytlab-server: (each user may render for |render time is not limited)/ && !f { print; f = 1 }' || true)
[ -n "$render_line" ] \
  || refuse "the server logged no render-time line: it is from before #1376 and counts RENDER_MINUTES_PER_DAY in minutes of audio. Deploy a build with #1376."
[ "$render_line" = "$render_want" ] \
  || refuse "the server logged \"${render_line#edytlab-server: }\", not \"${render_want#edytlab-server: }\" from RENDER_MINUTES_PER_DAY."
# Edit slots (#1340): unset in compose, so one fewer than the cores the
# server sees, at least 1. It must see the host's cores (no CPU limit hides
# them) and keep one free for everything else.
host_cores=$(ssh "$host" nproc || true)
case "$host_cores" in ''|*[!0-9]*) host_cores= ;; esac
want_slots=$(( ${host_cores:-0} - 1 )); [ "$want_slots" -ge 1 ] || want_slots=1
slots_line=$(ssh "$host" "cd /srv/edytlab/app && sudo docker compose logs --no-log-prefix --since '$server_started' server" \
  | awk '/^edytlab-server: agent tools work on audio [0-9]+ at a time/ && !f { print; f = 1 }' || true)
[ "$slots_line" = "edytlab-server: agent tools work on audio $want_slots at a time ($host_cores cores); the rest wait their turn" ] \
  || refuse "the server's edit-slot line is \"${slots_line:-missing}\", not $want_slots at a time on the host's ${host_cores:-unknown} cores (a server from before #1340 prints none)."
# Caddy's own warnings print the whole request (client address, browser,
# Referer, the URL with its query: file paths with user ids, a one-time
# ?code=) unless the Caddyfile's log filter is loaded; the journal keeps them
# 30 days. Ask the running Caddy for the filter it loaded, and look for any
# request fields it has logged since it started.
caddy_fix="Check that /srv/edytlab/app/Caddyfile on $host is the kit's, then run there: cd /srv/edytlab/app && sudo docker compose up -d --force-recreate caddy; and deploy again."
fields=$(ssh "$host" "cd /srv/edytlab/app && sudo docker compose exec -T caddy wget -qO- http://localhost:2019/config/logging/logs/default/encoder/fields" || true)
case "$fields" in
  *'"request":{"filter":"delete"}'*) ;;
  *) refuse "the running Caddy has no log filter that drops the request (got: ${fields:-nothing}); its warnings would log client addresses and URLs. $caddy_fix" ;;
esac
case "$fields" in
  *'"error":{"filter":"regexp"'*) ;;
  *) refuse "the running Caddy's log filter does not mask addresses in error text (got: $fields). $caddy_fix" ;;
esac
started=$(ssh "$host" "cd /srv/edytlab/app && sudo docker inspect -f '{{.State.StartedAt}}' \$(sudo docker compose ps -q caddy)" || true)
case "$started" in
  20[0-9][0-9]-*) ;;
  *) refuse "could not read when Caddy started (got: ${started:-nothing}). $caddy_fix" ;;
esac
# The admin API logs each call with its own uri and headers (this check's
# query above among them); it listens only inside Caddy, so skip its lines.
leaked=$(ssh "$host" "cd /srv/edytlab/app && sudo docker compose logs --since '$started' caddy" \
  | grep -v '"logger":"admin.api"' | grep -c -E '"(remote_ip|client_ip|uri|headers)"' || true)
[ "$leaked" = 0 ] || refuse "Caddy logged $leaked line(s) with request fields since it started at $started: the log filter is not working. $caddy_fix Those lines stay in the journal up to 30 days; sudo journalctl --rotate && sudo journalctl --vacuum-time=1s removes them now, with every other log line (README, Logs)."
# The audio budget must be what the server derives from MEM_LIMIT (less
# 4 GiB for stems and 2 GiB for itself, never under 2 GiB, PR 1324), or it
# is not reading the container's limit.
want=$(( mem_mib - 6144 )); [ "$want" -ge 2048 ] || want=2048
# The server's own line from this start: the first one since it started.
line=$(ssh "$host" "cd /srv/edytlab/app && sudo docker compose logs --no-log-prefix --since '$server_started' server" \
  | awk '/^edytlab-server: decoded audio may hold / && !f { print; f = 1 }' || true)
line=${line#edytlab-server: }
budget=$(printf '%s' "$line" | sed -n 's/^decoded audio may hold \([0-9]*\) MiB at once.*/\1/p')
[ "$budget" = "$want" ] \
  || refuse "the server's audio budget is ${budget:-not logged} MiB, not the $want MiB MEM_LIMIT=$mem_limit gives: it is not reading the container's memory limit (is the host cgroup v2, and does compose's mem_limit apply?). Stop it."
# From PR 1327 the line also names where the figure came from
# ("..., from the cgroup v2 memory limit (10240 MiB)"); where it does, it
# must be the cgroup v2 limit, equal to MEM_LIMIT. 435ace0's line ends at
# "at once" and is checked by the figure alone. From #1309 the line may end
# with "; one user at most N% of it while another user holds any"
# (--audio-memory-user-percent, default 50); nothing else may follow.
share=$(printf '%s' "$line" | sed -n 's/.*; one user at most \([0-9]*\)% of it while another user holds any$/\1/p')
head=${line%"; one user at most $share% of it while another user holds any"}
[ -n "$share" ] || head=$line
case "$head" in
  *"MiB at once") ;;
  *"MiB at once, from the cgroup v2 memory limit ($mem_mib MiB)") ;;
  *) refuse "the server's audio budget came from somewhere other than the container's cgroup v2 limit of $mem_mib MiB: '${line#decoded audio may hold }'." ;;
esac
if [ -n "$share" ]; then
  [ $(( 10#$share )) -eq $(( 10#$user_share )) ] \
    || refuse "the server logged a per-user audio share of $share%, not AUDIO_MEMORY_USER_PERCENT=$user_share."
  echo "audio budget: $budget MiB of $mem_limit; one user at most $share% while another holds any"
else
  echo "audio budget: $budget MiB of $mem_limit"
fi
if [ -n "$check_host" ]; then
  ssh "$host" "curl -fsS -o /dev/null https://$check_host/" \
    || refuse "the server is up, but https://$check_host/ does not answer (DNS record? Turnstile hostname?). Leave CAPTCHA off in Supabase."
  echo "bot check: https://$check_host/ answers; test sign-in before turning on CAPTCHA in Supabase (README, Bot check)."
fi
echo "live: edytlab-server:$tag on $host"
