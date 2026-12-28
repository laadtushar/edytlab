# Filming a story with sound

Two helpers for re-recording the site's demos and clips in a Linux cloud session. The setup they assume
(packages, `tauri-driver`, a debug build of the app) is "Recording in a Linux cloud session" in
`docs/agents/website.md`; `run-take.sh` does its steps 4 to 6 in one command.

```sh
# a story with no model (Apple Lossless drop, MCP project open): no key, no spend
DUMMY=1 ./run-take.sh 9-alac-drop alac-1
# a story that calls Claude: the key from the session's secret store, capped at $4 by the proxy
ANTHROPIC_KEY=... BUDGET=4 ./run-take.sh 8-demo-dj-beatmatched-transition dj-1
python3 verify-take.py "${TMPDIR:-/tmp}/edytlab-takes-$(id -u)/dj-1" 8-demo-dj-beatmatched-transition
```

- `run-take.sh <story-id> <run-name>` refuses to start while another native run is up, wipes and refills
  `$RUN_ROOT/<run-name>` (default `${TMPDIR:-/tmp}/edytlab-takes-<uid>`, owner-only), stops everything it started even when interrupted, and films at device scale 2
  (`SCREEN=3300x2200x24 GDK_SCALE=2`, what `make-demo-videos.mjs`'s `CROP` expects). `APP` overrides the
  binary (default `<repo>/target/debug/edytlab-desktop`); `EXTRA_ENV` passes story settings, such as
  `EXTRA_ENV="MCP_PROJECT=/home/dj/Music/vocal-demo"` for `10-mcp-open`. The spend lands in
  `usage-<story-id>.json`, and `monitor.log` samples load, X memory and the encoder's CPU every 5 s.
- `verify-take.py <run folder> <story-id>` reads the take before it is cut: status, frame rate, dropped or
  duplicated frames, decode errors, spend, and for a DJ demo the loudness and tempo of each listening window.
  It needs `numpy`.

A real take spends money: state the expected cost and get the owner's OK before running one with a key.
