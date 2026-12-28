#!/usr/bin/env bash
# Tests the uptime Worker locally, with no Cloudflare account: wrangler dev
# runs it in workerd against a local edytlab-server, with a stand-in for
# Resend. It checks: nothing is mailed while the server answers; one failed
# check mails nothing; two in a row mail "not answering" (refused port,
# HTTP 502, no answer in 10 s); the next failures mail nothing more; the
# first good check mails "back up"; a mail Resend refuses is tried again.
# Run from deploy/: bash uptime/uptime-test.sh   (needs Docker, Node, python3)
# SERVER_IMAGE: an edytlab-server image (default edytlab-server:latest).
set -euo pipefail
image=${SERVER_IMAGE:-edytlab-server:latest}
sp=18787 mp=18900 wp=18999
for port in $sp $mp $wp; do
  ! (exec 3<>/dev/tcp/127.0.0.1/$port) 2>/dev/null || { echo "port $port is in use; stop what holds it"; exit 2; }
done
work=$(mktemp -d); name=uptimetest$$
pids=()
cleanup() {
  docker rm -f "$name" >/dev/null 2>&1 || true
  # Each helper runs in its own process group (setsid), so wrangler's
  # workerd children go with it.
  for p in "${pids[@]}"; do kill -- "-$p" 2>/dev/null || true; done
  rm -rf "$work"
}
trap cleanup EXIT
# Resend stand-in: logs each mail; answers 500 while $work/refuse exists.
cat > "$work/mail.py" <<PY
import http.server, json, os
class H(http.server.BaseHTTPRequestHandler):
    def do_POST(self):
        b = json.loads(self.rfile.read(int(self.headers["content-length"])))
        refuse = os.path.exists("$work/refuse")
        with open("$work/mails", "a") as f: f.write(("REFUSED " if refuse else "") + b["subject"] + "\n")
        self.send_response(500 if refuse else 200); self.end_headers()
    def log_message(self, *a): pass
http.server.HTTPServer(("127.0.0.1", $mp), H).serve_forever()
PY
cat > "$work/stand-in.py" <<PY
import http.server, socket, sys
if sys.argv[1] == "502":
    class H(http.server.BaseHTTPRequestHandler):
        def do_GET(self): self.send_response(502); self.end_headers()
        def log_message(self, *a): pass
    http.server.HTTPServer(("127.0.0.1", $sp), H).serve_forever()
s = socket.socket(); s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
s.bind(("127.0.0.1", $sp)); s.listen(8); held = []
while True: held.append(s.accept()[0])  # accepts, never answers
PY
touch "$work/mails"; setsid python3 "$work/mail.py" & pids+=($!)
docker run -d --name "$name" --network host --tmpfs /data:uid=65532 "$image" \
  --bind 127.0.0.1:$sp --dev-user test --origin http://localhost:$sp --data-root /data >/dev/null
sed "s#https://api.resend.com/emails#http://127.0.0.1:$mp/emails#" "$(dirname "$0")/worker.js" > "$work/worker.js"
sed "s#<KV namespace id>#local-test#" "$(dirname "$0")/wrangler.jsonc" > "$work/wrangler.jsonc"
printf '%s\n' "HEALTH_URL=http://127.0.0.1:$sp/healthz" "ALERT_FROM=alerts@mail.example.invalid" \
  "ALERT_TO=owner@example.invalid" "RESEND_API_KEY=re_test_not_a_key" > "$work/.dev.vars"
(cd "$work" && exec setsid npx --yes wrangler@4.177.0 dev --test-scheduled --ip 127.0.0.1 --port $wp > "$work/wrangler.log" 2>&1) & pids+=($!)
for _ in $(seq 60); do grep -q "Ready on" "$work/wrangler.log" 2>/dev/null && break; sleep 1; done
fails=0
wait_up() { # the server answers within 60 s, or the test fails
  for _ in $(seq 60); do curl -fs -o /dev/null http://127.0.0.1:$sp/healthz && return; sleep 1; done
  echo "FAIL the server did not answer /healthz within 60 s"; exit 1
}
check() { # check <label> <mails expected so far> [last subject]
  curl -s -o /dev/null --max-time 30 "http://127.0.0.1:$wp/cdn-cgi/handler/scheduled?cron=*/5+*+*+*+*" || true
  local n; n=$(wc -l < "$work/mails")
  if [ "$n" = "$2" ] && { [ -z "${3:-}" ] || [ "$(tail -1 "$work/mails")" = "$3" ]; }; then echo "ok   $1"
  else echo "FAIL $1: $n mails, last: $(tail -1 "$work/mails")"; fails=$((fails + 1)); fi
}
wait_up
down="edytlab: 127.0.0.1:$sp is not answering"; up="edytlab: 127.0.0.1:$sp is back up"
check "server up: no mail" 0
docker stop "$name" >/dev/null
check "one refused connection: no mail" 0
check "second in a row: mails down" 1 "$down"
check "third: no more mail" 1
docker start "$name" >/dev/null; wait_up
check "answers again: mails back up" 2 "$up"
check "still up: no mail" 2
docker stop "$name" >/dev/null
check "one failure then up (part 1)" 2
docker start "$name" >/dev/null; wait_up
check "one failure then up: no mail" 2
docker stop "$name" >/dev/null
python3 "$work/stand-in.py" 502 & p=$!; sleep 1
check "HTTP 502 once" 2
check "HTTP 502 twice: mails down" 3 "$down"
kill $p; wait $p 2>/dev/null || true
docker start "$name" >/dev/null; wait_up
check "back up after 502" 4 "$up"
docker stop "$name" >/dev/null
python3 "$work/stand-in.py" hang & p=$!; sleep 1
check "no answer once" 4
check "no answer twice: mails down" 5 "$down"
kill $p; wait $p 2>/dev/null || true
docker start "$name" >/dev/null; wait_up
check "back up after the hang" 6 "$up"
docker stop "$name" >/dev/null; touch "$work/refuse"
check "refused mail: one failure" 6
check "refused mail: Resend says 500" 7 "REFUSED $down"
rm "$work/refuse"
check "the mail is tried again" 8 "$down"
check "and not again" 8
[ "$fails" = 0 ] && echo "uptime Worker: all checks passed" || { echo "uptime Worker: $fails failed"; exit 1; }
