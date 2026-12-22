#!/usr/bin/env bash
# Report whether a commit is green: the six required checks of CLAUDE.md
# "Green", read from the GitHub check-runs REST API (GraphQL is refused in
# cloud sessions).
#
#   scripts/ci-green.sh <sha> [--wait]
#
# Prints GREEN, FAIL <names> or PENDING <names>. Exit 0, 1, 2 respectively
# (3 if the API call itself fails).
# The macOS leg also counts as passed when GitHub never gave it a machine on
# three attempts on this commit (the first run and two re-runs), each with the
# annotation "was not acquired by Runner": CLAUDE.md "Green" allows that
# (Tushar, 22 Dec 2026, during GitHub's macOS arm64 capacity shortage). The
# output then says so: "GREEN (macOS: no machine on 3 attempts)".
# --wait polls every 90 s until the state is not PENDING.
# Names are compared literally (jq `==`), never as regexes: the parentheses
# in "build (linux-x86_64)" break a regex match.
set -euo pipefail

REPO=${REPO:-laadtushar/edytlab}
REQUIRED=(
  "build (linux-x86_64)"
  "build (macos-arm64)"
  "build (windows-x86_64)"
  "frontend (test)"
  "e2e (chromium)"
  "website (test)"
)

sha="" wait=0
for arg in "$@"; do
  case "$arg" in
    --wait) wait=1 ;;
    -h | --help) sed -n '2,10p' "$0"; exit 0 ;;
    -*) echo "unknown flag: $arg" >&2; exit 64 ;;
    *) sha=$arg ;;
  esac
done
[ -n "$sha" ] || { echo "usage: $0 <sha> [--wait]" >&2; exit 64; }

required_json=$(printf '%s\n' "${REQUIRED[@]}" | jq -R . | jq -sc .)
MAC="build (macos-arm64)"
NO_MACHINE_ATTEMPTS=3

# How many of this commit's macOS check runs GitHub cancelled without ever
# giving a machine (its "not acquired" annotation), if the newest one is such
# a cancel; 0 otherwise.
mac_no_machine_count() {
  local ids latest n=0 id
  ids=$(jq -r --arg n "$MAC" '[.[] | select(.name == $n)] | sort_by(.id) | .[] | "\(.id) \(.conclusion)"' <<<"$1")
  latest=$(tail -n1 <<<"$ids")
  [ "${latest#* }" = cancelled ] || { echo 0; return; }
  while read -r id conclusion; do
    [ "$conclusion" = cancelled ] || continue
    if gh api "repos/$REPO/check-runs/$id/annotations" --jq '.[].message' | grep -qF 'was not acquired by Runner'; then
      n=$((n + 1))
    fi
  done <<<"$ids"
  [ "$(gh api "repos/$REPO/check-runs/${latest%% *}/annotations" --jq '.[].message' | grep -cF 'was not acquired by Runner')" -gt 0 ] || n=0
  echo "$n"
}

check_once() {
  local runs
  local runs mac_ok=false
  runs=$(gh api --paginate "repos/$REPO/commits/$sha/check-runs?per_page=100&filter=all" --jq '.check_runs[] | {id, name, status, conclusion}' | jq -sc .) || return 3
  if [ "$(mac_no_machine_count "$runs")" -ge "$NO_MACHINE_ATTEMPTS" ]; then mac_ok=true; fi
  jq -r --argjson req "$required_json" --arg mac "$MAC" --argjson mac_ok "$mac_ok" '
    . as $runs
    | [$req[] as $n
       | ([$runs[] | select(.name == $n)] | sort_by(.id) | last) as $r
       | {name: $n, done: ($r != null and $r.status == "completed"),
          ok: ($r != null and (($r.conclusion | IN("success", "skipped", "neutral"))
                               or ($n == $mac and $mac_ok)))}] as $s
    | if ([$s[] | select(.done and (.ok | not)) | .name] | length) > 0
      then "FAIL " + ([$s[] | select(.done and (.ok | not)) | .name] | join(", "))
      elif ([$s[] | select(.done | not) | .name] | length) > 0
      then "PENDING " + ([$s[] | select(.done | not) | .name] | join(", "))
      elif $mac_ok then "GREEN (macOS: no machine on 3 attempts)"
      else "GREEN" end' <<<"$runs"
}

while :; do
  state=$(check_once) || { echo "could not read check runs for $sha" >&2; exit 3; }
  case "$state" in
    PENDING*) [ "$wait" = 1 ] || break; echo "$state" >&2; sleep 90 ;;
    *) break ;;
  esac
done
echo "$state"
case "$state" in
  GREEN*) exit 0 ;;
  FAIL*) exit 1 ;;
  *) exit 2 ;;
esac
