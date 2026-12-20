#!/usr/bin/env bash
# Report whether a commit is green: the six required checks of CLAUDE.md
# "Green", read from the GitHub check-runs REST API (GraphQL is refused in
# cloud sessions).
#
#   scripts/ci-green.sh <sha> [--wait]
#
# Prints GREEN, FAIL <names> or PENDING <names>. Exit 0, 1, 2 respectively
# (3 if the API call itself fails).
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

check_once() {
  local runs
  runs=$(gh api --paginate "repos/$REPO/commits/$sha/check-runs?per_page=100" --jq '.check_runs[] | {name, status, conclusion}' | jq -sc .) || return 3
  jq -r --argjson req "$required_json" '
    . as $runs
    | [$req[] as $n
       | ([$runs[] | select(.name == $n)] | last) as $r
       | {name: $n, done: ($r != null and $r.status == "completed"),
          ok: ($r != null and ($r.conclusion | IN("success", "skipped", "neutral")))}] as $s
    | if ([$s[] | select(.done and (.ok | not)) | .name] | length) > 0
      then "FAIL " + ([$s[] | select(.done and (.ok | not)) | .name] | join(", "))
      elif ([$s[] | select(.done | not) | .name] | length) > 0
      then "PENDING " + ([$s[] | select(.done | not) | .name] | join(", "))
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
  GREEN) exit 0 ;;
  FAIL*) exit 1 ;;
  *) exit 2 ;;
esac
