#!/bin/bash
# Films the terminal half of edit-from-claude-code: `claude mcp add`, one request, the reply.
# usage: take.sh <out.mp4>
#   STYLE=p (default) one-shot `claude -p "..."`; STYLE=chat the interactive session, then /exit.
#   ANTHROPIC_BASE_URL / ANTHROPIC_API_KEY from the caller: the real API for a take, fake-anthropic.mjs for a dummy.
#   Needs an X display ($DISPLAY, default :99, 1920x1080) with a window manager, xdotool, ffmpeg, Claude Code
#   and edytlab-mcp on PATH.
set -e
HERE=$(cd "$(dirname "$0")" && pwd)
OUT=$1; export DISPLAY=${DISPLAY:-:99}
U=${DEMO_USER:-dj}; ASK='Fade in the first second of the vocal track'
"$HERE/reset.sh"
"$HERE/term.sh"; sleep 2
W=$(xdotool search --name demo | head -1); xdotool windowactivate --sync "$W"
xdotool type --delay 20 'clear'; xdotool key Return; sleep 1
xdotool mousemove 1919 1079   # the pointer out of shot
ffmpeg -loglevel error -y -f x11grab -framerate 30 -video_size 1920x1080 -i "$DISPLAY" \
  -c:v libx264 -preset ultrafast -crf 18 -pix_fmt yuv420p "$OUT" & FF=$!
# Stop the recorder however the script ends, keeping the script's own exit status.
trap 'st=$?; kill -INT "$FF" 2>/dev/null; wait "$FF" 2>/dev/null; exit $st' EXIT
sleep 2
xdotool type --delay 45 'claude mcp add edytlab -- edytlab-mcp --project ~/Music/vocal-demo'; sleep 0.6; xdotool key Return; sleep 4
if [ "${STYLE:-p}" = chat ]; then
  xdotool type --delay 60 'claude'; sleep 0.4; xdotool key Return; sleep 7
  xdotool type --delay 55 "$ASK"; sleep 0.6; xdotool key Return
else
  sleep 1; xdotool type --delay 55 "claude -p \"$ASK\""; sleep 0.6; xdotool key Return
fi
# The turn has ended once the session log holds the fade call and an end_turn
# (Claude Code logs the call as "attributionMcpTool":"fade").
done_ok=
for _ in $(seq 1 "${WAIT:-150}"); do
  sleep 1
  if grep -q '"fade' /home/"$U"/.claude/projects/*/*.jsonl 2>/dev/null && grep -q end_turn /home/"$U"/.claude/projects/*/*.jsonl 2>/dev/null; then done_ok=1; break; fi
done
sleep 5
if [ "${STYLE:-p}" = chat ]; then xdotool type --delay 60 '/exit'; sleep 0.5; xdotool key Return; sleep 3; else sleep 1; fi
if [[ -z $done_ok ]]; then echo "no fade call and end_turn within ${WAIT:-150} s: take not finished" >&2; exit 1; fi
echo "filmed $OUT"
