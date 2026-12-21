#!/usr/bin/env python3
"""A minimal stdio MCP client: runs edytlab-mcp on a project and sends a list of [method, params] calls.

usage: mcp-call.py <project dir> <mode> '<json list of [method, params]>'
Prints each answer as one JSON line. The rig uses it to load the fixture before a take.
"""
import json, subprocess, sys

proc = subprocess.Popen(["edytlab-mcp", "--project", sys.argv[1], "--mode", sys.argv[2]],
                        stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=sys.stderr, text=True)
next_id = 0

def rpc(method, params=None, notify=False):
    global next_id
    msg = {"jsonrpc": "2.0", "method": method}
    if params is not None:
        msg["params"] = params
    if not notify:
        next_id += 1
        msg["id"] = next_id
    proc.stdin.write(json.dumps(msg) + "\n")
    proc.stdin.flush()
    if notify:
        return None
    while True:
        answer = json.loads(proc.stdout.readline())
        if answer.get("id") == next_id:
            return answer

rpc("initialize", {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "rig", "version": "0"}})
rpc("notifications/initialized", notify=True)
for call in json.loads(sys.argv[3]):
    print(json.dumps(rpc(call[0], call[1] if len(call) > 1 else {})))
