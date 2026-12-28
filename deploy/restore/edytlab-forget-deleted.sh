#!/usr/bin/env bash
# Run after restoring /srv/edytlab/data from a backup, before the server
# starts on it. It deletes again every account deleted since that backup was
# taken, including one whose deletion record (<data>/deleted/<id>, kept 8
# days) was lost with the old disk.
#
# Supabase is the record of who still has an account: deleting an account
# deletes its Supabase user first and touches nothing on disk if that fails
# (crates/web-server/src/account.rs, step 4). So an id on disk that Supabase
# no longer has belongs to a deleted account. This needs no list of its own
# and works for a backup of any age.
#
# For each such id it writes the server's own tombstone (<data>/deleted/<id>
# holding the Unix second now, owner 65532) and drops the id's waitlist line.
# The server deletes the rest at start with the code every deletion uses
# (Admission::load, finish_deletions, remove_leftovers): the user's folder,
# usage counts and staging. The tombstone also refuses the id's old sign-in
# tokens for 8 days, as after any deletion.
#
# Dry run by default: lists what it would remove and changes nothing.
#   edytlab-forget-deleted.sh            # list
#   edytlab-forget-deleted.sh --apply N  # do it; N = the count the list showed
#   add --many when more than a quarter of the accounts on disk would go
#
# Refuses, changing nothing, when: the server is running; Supabase cannot be
# reached or gives anything but a whole list (every page answers 200, every
# id is a user id, the ids gathered match X-Total-Count with no duplicates);
# a name on disk is not a user id; or N is not the count it finds now.
# A wrong or reset Supabase project would answer a whole, empty list, so it
# also refuses when SUPABASE_URL is not the project the data belongs to
# (<data>/supabase-project, written by deploy.sh and restored with the
# data), when not one id on disk is in Supabase's list, and when more than a
# quarter of the accounts on disk would go without --many (with 1 to 3
# accounts, any one going needs --many).
#
# Reads SUPABASE_URL from /srv/edytlab/app/.env and the secret key from
# /etc/edytlab/supabase-secret.key (the files deploy.sh uses). Overrides:
# DATA_DIR, APP_ENV, SECRET_FILE.
set -euo pipefail
umask 077

data=${DATA_DIR:-/srv/edytlab/data}
app_env=${APP_ENV:-/srv/edytlab/app/.env}
secret_file=${SECRET_FILE:-/etc/edytlab/supabase-secret.key}
uuid='^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$'
per_page=1000

fail() { echo "edytlab-forget-deleted: $1; nothing was changed." >&2; exit 1; }

apply='' many=''
while [ $# -gt 0 ]; do
  case "$1" in
    --apply) [[ ${2:-} =~ ^[0-9]+$ ]] || fail "--apply needs the count the dry run showed"; apply=$2; shift 2 ;;
    --many) many=1; shift ;;
    *) fail "usage: $0 [--apply N] [--many]" ;;
  esac
done

[ -d "$data/u" ] || fail "$data/u is missing: restore the data folder first"
# The same check as deploy.sh: any running container that mounts the data
# folder (catches `docker compose run` too).
if command -v docker > /dev/null; then
  running=$(docker ps -q --filter volume="$data") || fail "docker ps failed"
  [ -z "$running" ] || fail "a container that mounts $data is running; stop it first (docker compose stop server)"
fi

[ -f "$app_env" ] || fail "$app_env is missing"
supa_url=$(sed -n 's/^SUPABASE_URL=//p' "$app_env" | tail -n 1)
supa_url=${supa_url%/}
[[ $supa_url =~ ^https://[a-z0-9]+\.supabase\.co$ || ${ALLOW_LOOPBACK_SUPABASE:-} = 1 ]] \
  || fail "SUPABASE_URL in $app_env is not a Supabase project URL"
[ -f "$secret_file" ] && [ ! -L "$secret_file" ] \
  && [ $(( 8#$(stat -c %a "$secret_file") & 8#077 )) = 0 ] \
  || fail "$secret_file is missing or others can read it"
# The project the data belongs to, pinned at deploy and restored with it.
ref=${supa_url#*://}; ref=${ref%%.supabase.co}
[ -f "$data/supabase-project" ] \
  || fail "$data/supabase-project is missing; if you are sure which project these accounts are in, write its ref there (echo <ref> > $data/supabase-project)"
pinned=$(tr -d ' \r\n' < "$data/supabase-project")
[ "$pinned" = "$ref" ] || fail "SUPABASE_URL names project $ref, but the data belongs to $pinned"
key=$(tr -d '\r\n' < "$secret_file")
[ -n "$key" ] || fail "$secret_file is empty"

# Every user id on disk, from each place the server keeps one.
declare -A on_disk=()
bad=()
note() { if [[ $1 =~ $uuid ]]; then on_disk[$1]=1; else bad+=("$2"); fi; }
shopt -s nullglob
for d in "$data"/u/*/; do d=${d%/}; note "${d##*/}" "u/${d##*/}"; done
for d in "$data"/staging/*/; do d=${d%/}; note "${d##*/}" "staging/${d##*/}"; done
for f in "$data"/usage/*; do
  n=${f##*/}; n=${n%.tmp}; n=${n%.json}; note "$n" "usage/${f##*/}"
done
if [ -f "$data/waitlist" ]; then
  while read -r id _; do [ -n "$id" ] && note "$id" "a waitlist line"; done < "$data/waitlist"
fi
[ ${#bad[@]} = 0 ] || fail "not user ids, check by hand: ${bad[*]}"

# Every user Supabase has now, page by page; anything short of a whole list
# stops here.
declare -A live=()
total='' got=0 page=1
hdr=$(mktemp); body=$(mktemp); trap 'rm -f "$hdr" "$body"' EXIT
while :; do
  code=$(curl -sS --max-time 30 -o "$body" -D "$hdr" -w '%{http_code}' \
    -H @<(printf 'apikey: %s\nAuthorization: Bearer %s\n' "$key" "$key") \
    "$supa_url/auth/v1/admin/users?page=$page&per_page=$per_page") \
    || fail "Supabase could not be reached"
  [ "$code" = 200 ] || fail "Supabase answered HTTP $code for page $page (paused project? wrong key?)"
  if [ "$page" = 1 ]; then
    total=$(tr -d '\r' < "$hdr" | sed -n 's/^[Xx]-[Tt]otal-[Cc]ount: *\([0-9]*\)$/\1/p' | tail -n 1)
    [ -n "$total" ] || fail "Supabase gave no X-Total-Count, so the list cannot be checked whole"
  fi
  ids=$(jq -r 'if (.users | type) == "array" then .users[].id else error("no users array") end' "$body" 2>/dev/null) \
    || fail "Supabase's answer for page $page has no users list"
  n=0
  while read -r id; do
    [ -n "$id" ] || continue
    id=${id,,}
    [[ $id =~ $uuid ]] || fail "Supabase listed an id that is not a user id"
    [ -z "${live[$id]:-}" ] || fail "Supabase listed $id twice; the list moved while paging, run again"
    live[$id]=1; n=$((n + 1))
  done <<< "$ids"
  got=$((got + n))
  [ "$n" -lt "$per_page" ] && break
  page=$((page + 1))
  [ "$page" -le 1000 ] || fail "more than 1000 pages; stopping"
done
[ "$got" = "$total" ] || fail "Supabase listed $got users but says it has $total"

# Gone from Supabase, on disk, and not already deleted on disk.
gone=()
for id in "${!on_disk[@]}"; do
  [ -n "${live[$id]:-}" ] || [ -e "$data/deleted/$id" ] || gone+=("$id")
done
mapfile -t gone < <(printf '%s\n' "${gone[@]}" | sed '/^$/d' | sort)

# A wrong, new or reset project answers a whole list that holds none of
# these accounts; real deletions never take most of them at once.
known=0 accounts=0 leaving=0
for id in "${!on_disk[@]}"; do [ -n "${live[$id]:-}" ] && known=$((known + 1)); done
for d in "$data"/u/*/; do
  d=${d%/}; [ -e "$data/deleted/${d##*/}" ] && continue
  accounts=$((accounts + 1)); [ -n "${live[${d##*/}]:-}" ] || leaving=$((leaving + 1))
done
[ "${#on_disk[@]}" = 0 ] || [ "$known" -gt 0 ] \
  || fail "not one of the ${#on_disk[@]} ids on disk is in Supabase's list: this is not the project these accounts are in"
if [ $((leaving * 4)) -gt "$accounts" ] && [ -z "$many" ]; then
  fail "$leaving of $accounts accounts on disk would go, more than a quarter; check the list, then add --many"
fi

echo "Supabase has $got users; ${#on_disk[@]} ids on disk; ${#gone[@]} deleted since the backup:"
for id in "${gone[@]}"; do
  where=()
  [ -d "$data/u/$id" ] && where+=("folder $(du -sh "$data/u/$id" | cut -f1)")
  [ -d "$data/staging/$id" ] && where+=("staging")
  compgen -G "$data/usage/$id.json*" > /dev/null && where+=("usage")
  [ -f "$data/waitlist" ] && grep -q "^$id " "$data/waitlist" && where+=("waitlist")
  echo "  $id: ${where[*]}"
done

if [ -z "$apply" ]; then
  [ ${#gone[@]} = 0 ] || echo "Dry run. To delete them: $0 --apply ${#gone[@]}"
  exit 0
fi
[ "$apply" = "${#gone[@]}" ] || fail "--apply $apply, but ${#gone[@]} are deleted now"

install -d -o 65532 -g 65532 -m 700 "$data/deleted"
now=$(date -u +%s)
for id in "${gone[@]}"; do
  printf '%s' "$now" > "$data/deleted/$id.tmp"
  chown 65532:65532 "$data/deleted/$id.tmp"
  mv "$data/deleted/$id.tmp" "$data/deleted/$id"
done
if [ -f "$data/waitlist" ] && [ ${#gone[@]} -gt 0 ]; then
  grep -v -F -f <(printf '%s \n' "${gone[@]}") "$data/waitlist" > "$data/waitlist.tmp" || true
  chown --reference="$data/waitlist" "$data/waitlist.tmp"
  chmod --reference="$data/waitlist" "$data/waitlist.tmp"
  mv "$data/waitlist.tmp" "$data/waitlist"
fi
echo "Wrote ${#gone[@]} tombstones. Start the server: it deletes their files at start."
