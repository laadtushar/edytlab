#!/usr/bin/env python3
"""A minimal stdio MCP client: runs edytlab-mcp on a project and sends a list of [method, params] calls.

usage: mcp-call.py <project dir> <mode> '<json list of [method, params]>'
Prints each answer as one JSON line. The rig uses it to load the fixture before a take.
"""
import itertools, json, os, subprocess, sys

# The project goes in as one `--project=<absolute path>` argument and the mode is one of the server's own, so
# nothing from the command line can reach edytlab-mcp as a flag of its own.
project = os.path.abspath(sys.argv[1])
mode = sys.argv[2]
if mode not in ("read", "edit", "full"):
    sys.exit(f"mode must be read, edit or full, not {mode!r}")
proc = subprocess.Popen(["edytlab-mcp", f"--project={project}", f"--mode={mode}"],
                        stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=sys.stderr, text=True)
ids = itertools.count(1)

def rpc(method, params=None, notify=False):
    """Send one JSON-RPC message; for a request, return the answer that carries its id."""
    msg = {"jsonrpc": "2.0", "method": method}
    if params is not None:
        msg["params"] = params
    if not notify:
        msg["id"] = next(ids)
    proc.stdin.write(json.dumps(msg) + "\n")
    proc.stdin.flush()
    if notify:
        return None
    while True:
        answer = json.loads(proc.stdout.readline())
        if answer.get("id") == msg["id"]:
            return answer

rpc("initialize", {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "rig", "version": "0"}})
rpc("notifications/initialized", notify=True)
failed = False
for call in json.loads(sys.argv[3]):
    answer = rpc(call[0], call[1] if len(call) > 1 else {})
    print(json.dumps(answer))
    # A JSON-RPC error or a tool result flagged isError fails the run, so callers' set -e sees it.
    if "error" in answer or answer.get("result", {}).get("isError"):
        failed = True
sys.exit(1 if failed else 0)
