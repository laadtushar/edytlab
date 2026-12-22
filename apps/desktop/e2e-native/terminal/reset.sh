#!/bin/bash
# A fresh demo project (one track, "vocal") and a Claude Code home for $DEMO_USER with onboarding done and no
# MCP server added. The key in ANTHROPIC_API_KEY is pre-approved, so Claude Code does not ask about it on film.
# The generated home is enough for `claude -p`. The interactive session (take.sh STYLE=chat) shows first-run screens
# this file does not pass: onboard once by hand and point CLAUDE_HOME_TEMPLATE at a copy of that home
# (claude.json and dotclaude/).
# $DEMO_USER must be a disposable account: its Claude Code home is deleted on every take.
set -e
HERE=$(cd "$(dirname "$0")" && pwd)
U=${DEMO_USER:-dj}; H=/home/$U; P=$H/Music/vocal-demo
pkill -u "$U" -x xterm || true; pkill -u "$U" -f edytlab-mcp || true; sleep 1
rm -rf "$P" "$H/.claude" "$H/.claude.json"
mkdir -p "$P" "$H/.claude"
cp "${FIXTURE:?FIXTURE: a wav (the voice() fixture)}" "$P/vocal.wav"
if [ -n "$CLAUDE_HOME_TEMPLATE" ]; then
  cp "$CLAUDE_HOME_TEMPLATE/claude.json" "$H/.claude.json"; cp -r "$CLAUDE_HOME_TEMPLATE/dotclaude/." "$H/.claude/"
  rm -f "$H/.claude/history.jsonl" "$H"/.claude/projects/*/*.jsonl
fi
python3 - "$H" "$P" <<'PY'
import json, os, sys
home, proj = sys.argv[1], sys.argv[2]
key = os.environ.get("ANTHROPIC_API_KEY", "")
path = f"{home}/.claude.json"
base = json.load(open(path)) if os.path.exists(path) else {}
approved = base.get("customApiKeyResponses", {}).get("approved", [])
if key and key[-20:] not in approved:
    approved.append(key[-20:])
base.update({
    "hasCompletedOnboarding": True,
    "hasSeenAutoDefaultNudge": True,
    "hasSeenAutoDefaultNotice": True,
    "verbose": True,
    "customApiKeyResponses": {"approved": approved, "rejected": []},
})
base.setdefault("projects", {}).setdefault(proj, {}).update({"hasTrustDialogAccepted": True, "hasCompletedProjectOnboarding": True})
base["projects"][proj]["mcpServers"] = {}
json.dump(base, open(path, "w"), indent=2)
# "default", not auto: auto mode's safety check cannot run against the dummy server.
json.dump({"theme": "dark", "permissions": {"defaultMode": "default", "allow": ["mcp__edytlab"]}},
          open(f"{home}/.claude/settings.json", "w"), indent=2)
PY
chown -R "$U:$U" "$H"
runuser -u "$U" -- python3 "$HERE/mcp-call.py" "$P" edit '[["tools/call",{"name":"load","arguments":{"path":"vocal.wav"}}]]' >/dev/null
echo reset
