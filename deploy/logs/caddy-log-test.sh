#!/usr/bin/env bash
# Checks that Caddy's own log lines carry no client address, browser, Referer,
# URL or query (which holds user ids and Supabase's one-time ?code=). Run it
# on a machine with Docker, from deploy/, after any change to the Caddyfile or
# the Caddy image:   bash logs/caddy-log-test.sh
# It runs the kit's Caddyfile in front of a stand-in upstream that serves a
# large file, then makes Caddy log what it logs when a client leaves
# mid-response (HTTP/1.1, HTTP/2 and HTTP/3), an upload is cut off, a body is
# oversized, plain HTTP or garbage reaches the TLS port, port 80 redirects,
# and the upstream is down. Exit 1 if any marker reaches the log. Caddy
# 2.11.9 logs nothing at all for some of these (a cancelled HTTP/3 request,
# a cut-off upload); 2.10 did, so they stay as checks.
# The HTTP/3 client is logs/h3-drop.py, which needs aioquic: give a Python
# that has it as H3_PYTHON (python3 -m venv v && v/bin/pip install aioquic).
set -euo pipefail
# The same image compose.yaml pins (mirror.gcr.io serves Docker Hub's images).
image=${CADDY_IMAGE:-mirror.gcr.io/library/$(sed -n 's/^ *image: \(caddy:.*\)$/\1/p' "$(dirname "$0")/../compose.yaml")}
h3py=${H3_PYTHON:-python3}
"$h3py" -c 'import aioquic' 2>/dev/null \
  || { echo "no aioquic in $h3py: the HTTP/3 check cannot run (set H3_PYTHON)"; exit 2; }
work=$(mktemp -d); net=caddylogtest$$
cleanup() { docker rm -f "$net-caddy" "$net-up" >/dev/null 2>&1 || true; docker network rm "$net" >/dev/null 2>&1 || true; rm -rf "$work"; }
trap cleanup EXIT
mkdir -p "$work/srv/api" "$work/sites"
head -c 200000000 /dev/zero > "$work/srv/api/file"; head -c 50000000 /dev/zero > "$work/big"
docker network create "$net" >/dev/null
docker run -d --name "$net-up" --network "$net" --network-alias server -v "$work/srv:/srv:ro" "$image" \
  caddy file-server --listen :8787 --root /srv >/dev/null
docker run -d --name "$net-caddy" --network "$net" -p 127.0.0.1:18443:443 -p 127.0.0.1:18443:443/udp -p 127.0.0.1:18080:80 \
  -e SITE_HOST=localhost -e ACME_EMAIL=ops@example.invalid \
  -v "$PWD/Caddyfile:/etc/caddy/Caddyfile:ro" -v "$work/sites:/etc/caddy/sites:ro" "$image" >/dev/null
sleep 3
# Caddy signs localhost with its own internal CA; trust that root, not any.
docker cp "$net-caddy:/data/caddy/pki/authorities/local/root.crt" "$work/ca.crt" >/dev/null
id=3f2a9c1e-1111-4222-8333-444455556666
u="https://localhost:18443/api/file?p=/data/u/$id/a.wav&code=SECRETCODE42"
h=(-s -o /dev/null --cacert "$work/ca.crt" -A UA-MARK-9 -e https://ref.example/REFMARK -H "Cookie: edytlab_session=COOKIEMARK")
curl "${h[@]}" --limit-rate 200k --max-time 2 "$u" || true                    # leaves mid-response, HTTP/2
curl "${h[@]}" --http1.1 --limit-rate 200k --max-time 2 "$u" || true          # the same, HTTP/1.1
"$h3py" -I "$(dirname "$0")/h3-drop.py" localhost 18443 "${u#https://localhost:18443}" UA-MARK-9 https://ref.example/REFMARK "$work/ca.crt" \
  || { echo "the HTTP/3 request did not get a response"; exit 2; }          # the same, HTTP/3
curl "${h[@]}" --limit-rate 1M --max-time 2 -T "$work/big" "$u" || true       # upload cut off
curl "${h[@]}" --http1.1 --limit-rate 1M --max-time 2 -T "$work/big" "$u" || true
curl "${h[@]}" --max-time 2 -H "Content-Length: 600000000" -X POST --data-binary @/dev/null "$u" || true
printf 'garbage\r\n\r\n' | timeout 2 bash -c 'cat > /dev/tcp/127.0.0.1/18443' || true
curl -s -o /dev/null --max-time 2 "http://localhost:18443/api/file?p=/data/u/$id/b&code=SECRETCODE42" || true
curl -s -o /dev/null --max-time 2 -A UA-MARK-9 "http://localhost:18080/api/file?p=/data/u/$id/c&code=SECRETCODE42" || true
docker stop "$net-up" >/dev/null; curl "${h[@]}" --max-time 3 "$u" || true      # upstream down
sleep 1
log=$(docker logs "$net-caddy" 2>&1)
gw=$(docker network inspect "$net" -f '{{(index .IPAM.Config 0).Gateway}}')
echo "Caddy logged $(printf '%s\n' "$log" | grep -c '"level":"\(warn\|error\)"') warnings or errors"
[ -z "${SHOW_LOG:-}" ] || printf '%s\n' "$log" | grep '"level":"\(warn\|error\)"'   # SHOW_LOG=1 prints them
bad=0
for m in "$gw" "$id" SECRETCODE42 UA-MARK-9 REFMARK COOKIEMARK '"remote_ip"' '"client_ip"' '"uri"' '"headers"'; do
  n=$(printf '%s\n' "$log" | grep -c -F -- "$m" || true)
  [ "$n" = 0 ] || { echo "LEAK: $m in $n line(s)"; bad=1; }
done
[ "$bad" = 0 ] && echo "no address, user id, query, browser or Referer in Caddy's log" || exit 1
