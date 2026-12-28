#!/usr/bin/env bash
# Films one story of the native suite with sound: steps 4-6 of "Recording in a Linux cloud session"
# (docs/agents/website.md) in one command. Starts a PulseAudio null sink and a fresh Claude proxy, runs the
# story at device scale 2 with RECORD=1, saves the proxy's spend, then stops everything it started.
#
#   run-take.sh <story-id> <run-name>
#
#   APP         the debug binary (default: <repo>/target/debug/edytlab-desktop)
#   RUN_ROOT    where runs go (default: $TMPDIR/edytlab-takes-<uid>); the run is $RUN_ROOT/<run-name>, wiped first
#   ANTHROPIC_KEY  the key for a story that calls Claude. DUMMY=1 passes a dummy key (stories with no model).
#   BUDGET      the proxy's spend cap in USD (default 4)
#   EXTRA_ENV   more VAR=value pairs for the suite, e.g. EXTRA_ENV="ALAC_DRY=1"
#
# Then check the take with verify-take.py.
set -u
ID=${1:?story id}; NAME=${2:?run name}
E2E=$(cd "$(dirname "$0")/.." && pwd)
APP=${APP:-$(cd "$E2E/../../.." && pwd)/target/debug/edytlab-desktop}
RUN_ROOT=${RUN_ROOT:-${TMPDIR:-/tmp}/edytlab-takes-$(id -u)}
RUN=$RUN_ROOT/$NAME
if pgrep -x "Xvfb|tauri-driver|edytlab-desktop|WebKitWebDriver" >/dev/null; then
  echo "another native run is up: $(pgrep -a -x "Xvfb|tauri-driver|edytlab-desktop|WebKitWebDriver")"; exit 3
fi
[[ -x "$APP" ]] || { echo "no app binary at $APP (set APP)"; exit 2; }
if curl -s -o /dev/null http://127.0.0.1:8788/; then echo "port 8788 is taken (another Claude proxy?)"; exit 3; fi
mkdir -p -m 700 "$RUN_ROOT"; rm -rf "$RUN"; mkdir -p -m 700 "$RUN"
SOCK=$RUN/pulse.sock
export PULSE_SERVER=unix:$SOCK
pulseaudio -D --exit-idle-time=-1 --disallow-exit --use-pid-file=no -n \
  -L "module-native-protocol-unix socket=$SOCK auth-anonymous=1" -L "module-null-sink sink_name=demo" >"$RUN/pulse.log" 2>&1
sleep 1
PULSE_PID=$(pgrep -n -x pulseaudio)
pactl set-default-sink demo || { echo "PulseAudio did not start: $RUN/pulse.log"; exit 4; }
PROXY=""; MON=""
# Stop everything this run started, also when it is interrupted, so the next run does not refuse to start.
cleanup() {
  [[ -n "$MON" ]] && kill "$MON" 2>/dev/null
  [[ -n "$PROXY" ]] && kill "$PROXY" 2>/dev/null
  for f in edytlab-desktop WebKitWebDriver tauri-driver openbox Xvfb; do pkill -x "$f"; done
  kill "$PULSE_PID" 2>/dev/null
}
trap cleanup EXIT
trap 'exit 130' INT TERM
cd "$E2E"
OUT=$RUN BUDGET_USD=${BUDGET:-4} PORT=8788 node claude-proxy.mjs >"$RUN/proxy.log" 2>&1 &
PROXY=$!
for _ in $(seq 1 20); do curl -sf http://127.0.0.1:8788/__usage >/dev/null && break; sleep 0.5; done
# On a shared machine the recording competes with other builds: raise the recording processes' priority
# where allowed (renice below 0 needs root) and log load, X memory and the encoder's CPU every 5 s.
( while :; do
    for p in $PULSE_PID $(pgrep -x Xvfb) $(pgrep -x edytlab-desktop) $(pgrep -f WebKitWebProcess) $(pgrep -f WebKitNetworkProcess) $(pgrep -x WebKitWebDriver); do renice -n -10 -p "$p" >/dev/null 2>&1; done
    x=$(pgrep -x Xvfb); f=""
    for p in $(pgrep -x ffmpeg); do grep -q ':99+' "/proc/$p/cmdline" 2>/dev/null && { f=$p; renice -n -10 -p "$p" >/dev/null 2>&1; }; done
    echo "$(date +%T) load=$(cut -d' ' -f1 /proc/loadavg) xvfb_shm=$([[ -n "$x" ]] && awk '/RssShmem/{print int($2/1024)}' "/proc/$x/status")M ff_cpu=$([[ -n "$f" ]] && ps -o %cpu= -p "$f") avail=$(free -m | awk '/Mem/{print $7}')M" >>"$RUN/monitor.log"
    sleep 5
  done ) &
MON=$!
K=${ANTHROPIC_KEY:-}; [[ -n "${DUMMY:-}" ]] && K=sk-dummy-not-a-key
# shellcheck disable=SC2086 # EXTRA_ENV is a list of VAR=value words
env NO_PROXY="127.0.0.1,localhost,${NO_PROXY:-}" no_proxy="127.0.0.1,localhost,${no_proxy:-}" \
  OUT="$RUN" APP="$APP" ANTHROPIC_E2E_KEY="$K" \
  ${EXTRA_ENV:-} RECORD=1 RECORD_AUDIO=demo.monitor SCREEN=3300x2200x24 GDK_SCALE=2 \
  ./run-suite.sh "$ID" >"$RUN/suite.log" 2>&1
echo "suite exit=$?" >>"$RUN/suite.log"
curl -s http://127.0.0.1:8788/__usage >"$RUN/usage-$ID.json"
cleanup; trap - EXIT
sleep 2
tail -4 "$RUN/suite.log"
echo "run folder: $RUN"
