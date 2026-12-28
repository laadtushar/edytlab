#!/bin/bash
# Opens the filmed terminal as $DEMO_USER in the demo project. Passes only what Claude Code needs:
# TOOL_PATH (default below) must hold claude and edytlab-mcp.
# ENABLE_TOOL_SEARCH=false so the edytlab tools are offered up front, not deferred behind a search.
U=${DEMO_USER:-dj}
runuser -u "$U" -- env -i DISPLAY="${DISPLAY:-:99}" HOME="/home/$U" USER="$U" LANG=C.UTF-8 LC_ALL=C.UTF-8 TERM=xterm-256color \
  PATH="${TOOL_PATH:-/usr/local/bin:/opt/node22/bin:/usr/bin:/bin}" \
  ANTHROPIC_BASE_URL="$ANTHROPIC_BASE_URL" ANTHROPIC_API_KEY="$ANTHROPIC_API_KEY" ENABLE_TOOL_SEARCH=false \
  DISABLE_AUTOUPDATER=1 CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1 \
  xterm -u8 -fullscreen -fa 'DejaVu Sans Mono' -fs 19 -bg '#14111c' -fg '#e8e4f0' -bw 0 -T demo \
  -e bash --norc -c 'cd ~/Music/vocal-demo && PS1="\[\e[38;5;141m\]~/Music/vocal-demo\[\e[0m\] \$ " exec bash --norc -i' >/dev/null 2>&1 &
