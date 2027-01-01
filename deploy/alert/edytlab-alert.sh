#!/usr/bin/env bash
# Owner alerts, using only what is already on the server or in a service we
# already use, at no cost:
#   edytlab-alert.sh disk          every 15 minutes (edytlab-disk.timer): the data disk,
#                                  and the journal past ALERT_JOURNAL_MB (500)
#   edytlab-alert.sh failed <unit> when a unit fails (OnFailure=, e.g. the backup)
#
# Disk: alerts once the data folder's filesystem is ALERT_DISK_PERCENT (50)
# full, well before the server refuses new accounts and writes at
# --disk-high-water (DISK_HIGH_WATER in the app's .env, 60 by default). "Full" is the server's own sum (admission.rs):
# (total - space available to non-root) / total.
#
# Every alert goes to the journal at priority err (journalctl -p err) and into
# /run/motd.d, so it shows at the next SSH login. If /etc/edytlab/alert.env
# exists (root:root, 600) it is also mailed through Resend, which already sends
# the sign-in mail from mail.edytlab.com (free plan: 100 mails a day, 3,000 a
# month, no card). Each alert is mailed at most once a day.
#   RESEND_API_KEY=<a Resend key with sending access to mail.edytlab.com only>
#   ALERT_FROM='edytlab alerts <alerts@mail.edytlab.com>'   (quoted: the file is read by the shell)
#   ALERT_TO=<owner's address>
set -euo pipefail
data_dir=${DATA_DIR:-/srv/edytlab/data}
limit=${ALERT_DISK_PERCENT:-50}
# The server's own mark, read (never sourced) from the app's .env, as compose does.
mark=$(sed -n 's/^DISK_HIGH_WATER=\([0-9]*\)$/\1/p' "${APP_ENV:-/srv/edytlab/app/.env}" 2>/dev/null | tail -n 1 || true)
mark=${mark:-60}
journal_dir=${JOURNAL_DIR:-/var/log/journal}
journal_mb=${ALERT_JOURNAL_MB:-500}
case "$journal_mb" in ""|*[!0-9]*) journal_mb=500 ;; esac
state=${ALERT_STATE_DIR:-/var/lib/edytlab-alert}
motd=${ALERT_MOTD_DIR:-/run/motd.d}
env_file=${ALERT_ENV:-/etc/edytlab/alert.env}
mkdir -p "$state" "$motd"

# alert <key> <subject> <text>: journal, login banner, and one mail a day.
alert() {
  local key=$1 subject=$2 text=$3
  logger -t edytlab-alert -p user.err -- "$subject: $text"
  printf '*** edytlab: %s\n    %s\n' "$subject" "$text" > "$motd/edytlab-$key"
  local today stamp="$state/$key.mailed"; today=$(date -u +%F)
  [ -f "$env_file" ] || return 0
  # Sourced as root: only root may be able to change it.
  if [ -L "$env_file" ] || [ "$(stat -c %u "$env_file")" != 0 ] \
     || [ $(( 8#$(stat -c %a "$env_file") & 8#077 )) != 0 ]; then
    logger -t edytlab-alert -p user.err -- "not mailing: $env_file must be owned by root, chmod 600"
    return 0
  fi
  [ "$(cat "$stamp" 2>/dev/null)" = "$today" ] && return 0
  local body
  if body=$(set -a; . "$env_file"; set +a
            jq -cn --arg f "$ALERT_FROM" --arg t "$ALERT_TO" --arg s "edytlab: $subject" \
                  --arg b "$text (host $(hostname), $(date -u '+%F %H:%M UTC'))" \
                  '{from: $f, to: [$t], subject: $s, text: $b}') \
     && (set -a; . "$env_file"; set +a
         printf '%s' "$body" | curl -fsS --max-time 20 -X POST "${RESEND_URL:-https://api.resend.com/emails}" \
           -H @<(printf 'Authorization: Bearer %s\n' "$RESEND_API_KEY") -H 'Content-Type: application/json' \
           --data-binary @- -o /dev/null); then
    echo "$today" > "$stamp"
  else
    logger -t edytlab-alert -p user.err -- "could not mail the alert above through Resend (check $env_file)"
  fi
}
# The day's mail stamp stays: a check that flaps across its threshold mails
# once a day, not on every run (Resend's free plan sends 100 a day).
clear_alert() { rm -f "$motd/edytlab-$1"; }

case "${1:-}" in
  disk)
    read -r blocks avail <<<"$(stat -f -c '%b %a' "$data_dir")"
    used=$(( (blocks - avail) * 100 / blocks ))
    if [ "$used" -ge "$limit" ]; then
      alert disk "data disk ${used}% full" \
        "$data_dir is ${used}% full (alert at ${limit}%). At ${mark}% the server stops new accounts and refuses writes. Free space or grow the volume."
    else
      clear_alert disk
    fi
    # The journal: capped at 1 GB, past half of it something is flooding the
    # logs and the oldest records (sshd, firewall) will go before 30 days.
    jbytes=$(du -sb "$journal_dir" 2>/dev/null | cut -f1 || true)
    if [ "${jbytes:-0}" -ge $(( journal_mb * 1000000 )) ]; then
      alert journal "logs at $(( jbytes / 1000000 )) MB" \
        "The journal holds $(( jbytes / 1000000 )) MB (alert at ${journal_mb} MB, cap 1 GB): something is flooding the logs. See journalctl --disk-usage and which unit logs most."
    else
      clear_alert journal
    fi ;;
  failed)
    # What failed and where to look; never log lines, which can name users'
    # files.
    unit=${2:?usage: edytlab-alert.sh failed <unit>}
    case "$unit" in *[!A-Za-z0-9@._-]*) unit=unknown ;; esac
    status=$(systemctl show -p ExecMainStatus --value "$unit" 2>/dev/null || true)
    case "$unit:$status" in
      # 10 is the script's own size cap; restic's 3 is a snapshot saved
      # without some files it could not read.
      edytlab-backup.service:10) why="stopped at its size cap; nothing was sent" ;;
      edytlab-backup.service:3) why="saved a snapshot without some files it could not read" ;;
      *) why="exited with status ${status:-unknown}" ;;
    esac
    alert "failed-$unit" "$unit failed" "$why. Details: journalctl -u $unit on $(hostname)." ;;
  *) echo "usage: edytlab-alert.sh disk | failed <unit>" >&2; exit 2 ;;
esac
