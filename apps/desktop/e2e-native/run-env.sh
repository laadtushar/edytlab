#!/usr/bin/env bash
# Start a virtual display, the fake model server and tauri-driver, with a
# fresh HOME so the app starts as a first launch. Prints the HOME used.
#
# Stops only what it started, by PID: `pkill -f` matches any command line
# that merely mentions the name, including the caller's own shell.
set -euo pipefail
# suite.mjs always passes OUT down (out-dir.mjs's answer). Run on its own with
# no OUT, this picks the same folder out-dir.mjs would: Node's os.tmpdir()
# (TMPDIR, then TMP, then TEMP, then /tmp, with a trailing slash dropped) and
# edytlab-native-<uid> in it, owner-only, refused if the name is a link, not
# a folder, or someone else's (a fixed name in a shared folder is somewhere
# another user can plant a link, S5443).
if [[ -z "${OUT:-}" ]]; then
  tmp=${TMPDIR:-${TMP:-${TEMP:-/tmp}}}
  [[ ${#tmp} -gt 1 ]] && tmp=${tmp%/}
  OUT="$tmp/edytlab-native-$(id -u)"
  # A file under the name makes mkdir fail; the check below says why.
  mkdir -p -m 700 "$OUT" 2>/dev/null || true
  if [[ -L "$OUT" || ! -d "$OUT" || "$(stat -c %u "$OUT")" != "$(id -u)" ]]; then
    echo "run-env.sh: $OUT is not a folder of yours; set OUT to a folder you own" >&2
    exit 1
  fi
  # mkdir -m applies only to a folder it makes. One others could write to may
  # hold a link planted at a log's name, so it is refused; one they could only
  # read is set back to owner-only.
  if (( 8#$(stat -c %a "$OUT") & 8#022 )); then
    echo "run-env.sh: $OUT has been writable by other users; delete it and run again" >&2
    exit 1
  fi
  chmod 700 "$OUT"
else
  mkdir -p -m 700 "$OUT"
fi
# Stop what a previous run started. By exact process name (`-x`), not by
# command line: `pkill -f` would match this shell too.
for name in edytlab-desktop WebKitWebDriver tauri-driver openbox Xvfb; do
  pkill -x "$name" 2>/dev/null || true
done
# The scripted model is a node process; find it by its own command line
# rather than `pkill -f`, which would match any shell that merely mentions
# the name.
for pid in $(pgrep -x node); do
  case "$(tr '\0' ' ' </proc/"$pid"/cmdline 2>/dev/null)" in
    *fake-llm.mjs*) kill "$pid" 2>/dev/null || true ;;
  esac
done
# Wait for them to be gone, not just signalled: a new Xvfb started while
# the old one is still shutting down finds display :99 taken, exits, and
# then the old one takes the display with it.
for _ in $(seq 1 40); do
  pgrep -x "Xvfb|openbox|tauri-driver|WebKitWebDriver|edytlab-desktop" >/dev/null 2>&1 || pgrep -x Xvfb >/dev/null 2>&1 || break
  sleep 0.25
done
for name in Xvfb openbox tauri-driver WebKitWebDriver edytlab-desktop; do
  pkill -9 -x "$name" 2>/dev/null || true
done
sleep 0.5
rm -f /tmp/.X99-lock /tmp/.X11-unix/X99 "$OUT"/*.pid
for _ in $(seq 1 20); do
  (exec 3<>/dev/tcp/127.0.0.1/4444) 2>/dev/null || break
  sleep 0.25
done
export E2E_HOME=${E2E_HOME:-$(mktemp -d /tmp/edytlab-home.XXXX)}
# A recording is real time: the display, the app and the encoder must get
# the CPU when they ask. With the kernel's autogroups (sched_autogroup)
# every session shares the CPU equally whatever its processes' nice, so on
# a machine shared with other sessions' builds (load 30 on 4 cores) the
# whole run got a fraction of a core and x11grab filmed a scale-2 page at
# 9 frames a second. Raising this session's autogroup to -19 (needs root, or
# CAP_SYS_NICE, for a negative value) gives it its share back; without
# the right it stays as it was. RECORD only: a test run has no deadline.
if [[ -n "${RECORD:-}" && -w /proc/self/autogroup ]]; then
  echo "${RECORD_NICE:--19}" >/proc/self/autogroup 2>/dev/null || true
fi
Xvfb :99 -screen 0 "${SCREEN:-1440x900x24}" >"$OUT/xvfb.log" 2>&1 &
echo $! >"$OUT/xvfb.pid"
# Wait for the display to accept connections before anything uses it.
for _ in $(seq 1 40); do
  [[ -S /tmp/.X11-unix/X99 ]] && DISPLAY=:99 xdotool getdisplaygeometry >/dev/null 2>&1 && break
  sleep 0.25
done
DISPLAY=:99 xdotool getdisplaygeometry >/dev/null 2>&1 || { echo "Xvfb did not start" >&2; exit 1; }
# A window manager, so native dialogs (the GTK file chooser) get focus the
# way they do on a desktop.
DISPLAY=:99 openbox >"$OUT/openbox.log" 2>&1 &
echo $! >"$OUT/openbox.pid"
sleep 1
# The scripted model, unless a real one already answers on :11434
# (LLM=real: llama-server with a local model, started separately).
if [[ "${LLM:-fake}" != real ]]; then
  node "$(dirname "$0")/fake-llm.mjs" >"$OUT/fake-llm.log" 2>&1 &
  echo $! >"$OUT/fake-llm.pid"
  # Something else already on :11434 (a real llama-server left running)
  # would answer in the fake's place and every scripted story would run
  # against it. The fake is up when its request log answers.
  for _ in $(seq 1 40); do
    curl -sf http://127.0.0.1:11434/__requests >/dev/null 2>&1 && break
    sleep 0.25
  done
  curl -sf http://127.0.0.1:11434/__requests >/dev/null 2>&1 || {
    echo "the fake model is not what answers on :11434 - stop the other server (or run with LLM=real)" >&2
    exit 1
  }
fi
# The app keeps its provider, keys and base URLs through the `keyring`
# crate. On Linux its primary store is the Secret Service, and this
# harness must not use one: the bus address below points at nothing, so
# the app always takes its fallback, the kernel keyring (#394), and that
# is what this script clears. An entry lives in the *session* keyring and
# is linked into the user's *persistent* one, so a run is isolated by
# neither a fresh HOME nor a fresh process. A first launch clears both; a
# restart within a story passes KEEP_KEYRING=1 to find its settings again.
#
# Both need a session keyring that every process of the run shares, which
# a desktop login provides (pam_keyinit) and a bare container does not:
# without one each lookup starts from nothing and a restart "forgets"
# everything. `run-suite.sh` supplies it; say so when it is missing.
#
# The explicit, unreachable bus address is deliberate. With it unset,
# libdbus autolaunches a session bus (`dbus-launch`) on a machine that has
# one installed, which on a recording machine means a running keyring and
# an unlock prompt in the middle of a story, and a run that keeps its
# settings in a store this script never clears. tauri-driver, and so the
# app it starts, inherits this.
export DBUS_SESSION_BUS_ADDRESS=unix:path=/nonexistent
if ! keyctl rdescribe @s >/dev/null 2>&1; then
  echo "run-env.sh: no session keyring; start the suite through run-suite.sh" >&2
fi
if [[ "${KEEP_KEYRING:-0}" != 1 ]]; then
  # The persistent keyring must be linked into the session keyring to be
  # possessed: clearing it through @u is "Permission denied".
  keyctl clear "$(keyctl get_persistent @s)" >/dev/null || echo "run-env.sh: could not clear the persistent keyring" >&2
  keyctl clear @s >/dev/null || echo "run-env.sh: could not clear the session keyring" >&2
fi
# tauri-driver cannot bind :4444 while the previous run's socket is still
# in TIME_WAIT, and exits when it cannot. Start it until it is answering.
#
# It also drives WebKitWebDriver on a second port (4445 by default); one
# still winding down from the last session made the *next* session's
# creation crash the driver — every other story failed with "fetch
# failed" — so each start takes a fresh native port.
started=0
for attempt in $(seq 1 30); do
  HOME="$E2E_HOME" DISPLAY=:99 XDG_DATA_HOME="$E2E_HOME/.local/share" XDG_CONFIG_HOME="$E2E_HOME/.config" \
    WEBKIT_DISABLE_COMPOSITING_MODE=1 tauri-driver --native-port "$((4500 + RANDOM % 4000))" >"$OUT/tauri-driver.log" 2>&1 &
  echo $! >"$OUT/tauri-driver.pid"
  for _ in $(seq 1 12); do
    sleep 0.25
    kill -0 "$(cat "$OUT/tauri-driver.pid")" 2>/dev/null || break
    if curl -fsS -o /dev/null http://127.0.0.1:4444/status 2>/dev/null; then started=1; break 2; fi
  done
  sleep 1
done
[[ "$started" = 1 ]] || { echo "tauri-driver did not start" >&2; tail -5 "$OUT/tauri-driver.log" >&2; exit 1; }
echo "$E2E_HOME"
