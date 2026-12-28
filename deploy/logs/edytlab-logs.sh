#!/usr/bin/env bash
# Deletes every server log line older than 30 days, by the clock, even on a
# quiet server (the owner's choice, 23 Dec 2026: the same as backups). Runs daily
# (edytlab-logs.timer). What holds a user id or an IP address on this host:
#   the journal: the app and Caddy (Docker's journald driver, no local cache),
#     the backup and alert units, sshd, the firewall (ufw), the kernel
#   /var/log/wtmp*, /var/log/btmp*: SSH logins and failed logins, with IPs
#   /var/log/lastlog: each account's last login, with its IP
# rsyslog is removed by provision.sh, so there are no /var/log/syslog,
# auth.log or ufw.log copies. Nothing here is in the backups: those hold
# DATA_DIR only, and the server writes no log files there.
#
# KEEP_DAYS is 28, not 30: the journal deletes whole files, a file spans up to
# a day (MaxFileSec=1day, and the rotation below), and this runs once a day,
# so the oldest line on disk is at most 28 + 1 + 1 = 30 days old.
set -euo pipefail
keep=${KEEP_DAYS:-28}
logdir=${LOG_DIR:-/var/log}
case "$keep" in ''|*[!0-9]*) echo "edytlab-logs: KEEP_DAYS must be a number" >&2; exit 2 ;; esac

# The journal: close today's file, then delete the files whose newest line is
# older than $keep days.
journalctl --rotate
journalctl --vacuum-time="${keep}d"

# Login records: keep only entries newer than the cutoff. utmpdump prints one
# entry a line, ending in its time in ISO form ([2026-12-23T12:00:00,000000+00:00]);
# in UTC those sort as text.
cutoff=$(date -u -d "-$keep days" '+%Y-%m-%dT%H:%M:%S')
# A rotated file may be gzipped (wtmp.1.gz): it is read and written back
# compressed. /var/log is root:root 755 (provision.sh), so no other account
# can swap a file for a link between the check and the write.
trim() { # trim <utmp file in> <utmp file out>
  TZ=UTC utmpdump "$1" 2>/dev/null \
    | awk -v c="$cutoff" '{ t = $NF; gsub(/^\[|\]$/, "", t); if (substr(t, 1, 19) >= c) print }' \
    | utmpdump -r > "$2" 2>/dev/null
}
for f in "$logdir"/wtmp "$logdir"/wtmp.* "$logdir"/btmp "$logdir"/btmp.*; do
  [ -f "$f" ] && [ ! -L "$f" ] || continue
  work=$(mktemp -d)
  case "$f" in
    *.gz) gzip -dc "$f" > "$work/in"; trim "$work/in" "$work/out"; gzip -c "$work/out" > "$work/out.gz"
          cat "$work/out.gz" > "$f" ;;   # in place: owner and mode stay
    *)    trim "$f" "$work/out"; cat "$work/out" > "$f" ;;
  esac
  rm -rf "$work"
done

# Last login per account: clear any older than the cutoff.
if [ -f "$logdir/lastlog" ]; then
  lastlog -b "$keep" 2>/dev/null | awk 'NR > 1 && $0 !~ /Never logged in/ { print $1 }' \
    | while read -r user; do lastlog -C -u "$user"; done
fi
