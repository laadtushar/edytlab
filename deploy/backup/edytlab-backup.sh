#!/usr/bin/env bash
# Nightly off-site backup of the data folder to Oracle Object Storage
# (Always Free, the same account as the server) with restic, through Oracle's
# Amazon S3 Compatibility API (the owner's choice, 22 Dec).
#
# Free limits on an account that is not upgraded: 20 GB of Standard,
# Infrequent Access and Archive data combined, and 50,000 Object Storage API
# requests a month
# (https://docs.oracle.com/en-us/iaas/Content/FreeTier/resourceref.htm).
# The account must never be upgraded: Oracle charges nothing unless it is.
# This script also stops itself before the bucket would pass BACKUP_MAX_GB
# (default 15, at most 17, so a prune's temporary copies still fit under 20):
# it then sends nothing, says why, and exits 10 (not 3: restic exits 3 for a
# snapshot saved without files it could not read), which fails the unit and
# sends the alert (edytlab-alert.sh).
#
# Keeps nothing older than 30 days (deletion is immediate, the owner 21 Dec):
# every night it forgets snapshots older than 29 days and prunes with no
# tolerance for unused data, so a deleted account's audio leaves the bucket
# within 30 days. If a prune cannot remove all unused data (its copies are
# capped), the run fails and the alert fires.
#
# Backs up DATA_DIR only. The key file (/etc/edytlab/server.key) is outside
# it on purpose and is never sent: a stolen backup without the key cannot
# unwrap users' API keys. Keep a copy of the key somewhere offline.
#
# Needs /etc/edytlab/backup.env (root:root, mode 600) with:
#   RESTIC_REPOSITORY=s3:https://<namespace>.compat.objectstorage.ap-mumbai-1.oci.customer-oci.com/edytlab-backups
#   RESTIC_PASSWORD=<long random; also keep it offline: without it the backup is unreadable>
#   AWS_ACCESS_KEY_ID=<Customer Secret Key of the backup-only IAM user: access key>
#   AWS_SECRET_ACCESS_KEY=<the same key's secret>
#   AWS_DEFAULT_REGION=ap-mumbai-1
#   DATA_DIR=/srv/edytlab/data
#   BACKUP_MAX_GB=15            (optional)
# The namespace is the tenancy's Object Storage namespace (Tenancy details in
# the console). Create the bucket by hand first (README, Backups).
set -euo pipefail
fail() { echo "edytlab-backup: $1" >&2; exit "${2:-1}"; }

# The file is run as root, so only root may be able to change it.
env_file=${BACKUP_ENV:-/etc/edytlab/backup.env}
[ -f "$env_file" ] && [ ! -L "$env_file" ] || fail "$env_file is missing or a link."
read -r owner mode <<<"$(stat -c '%u %a' "$env_file")"
[ "$owner" = 0 ] && [ $(( 8#$mode & 8#077 )) = 0 ] \
  || fail "$env_file must be owned by root with no group or other permissions (chmod 600)."
set -a; . "$env_file"; set +a

# Only Oracle's S3 endpoint, so a copied env file can't send backups to a
# service that bills. BACKUP_STAND_IN=1 is for the restore drill only.
oracle='^s3:https://[a-z0-9-]+\.compat\.objectstorage\.[a-z0-9-]+\.oci\.customer-oci\.com/[A-Za-z0-9._-]+(/[A-Za-z0-9._/-]*)?$'
if ! [[ $RESTIC_REPOSITORY =~ $oracle ]] && [ "${BACKUP_STAND_IN:-}" != 1 ]; then
  fail "RESTIC_REPOSITORY is not an Oracle Object Storage S3 endpoint; refusing to back up anywhere that can bill."
fi
max_gb=${BACKUP_MAX_GB:-15}
case "$max_gb" in ''|*[!0-9]*) fail "BACKUP_MAX_GB must be a whole number of GB." ;; esac
[ "$max_gb" -ge 1 ] && [ "$max_gb" -le 17 ] \
  || fail "BACKUP_MAX_GB=$max_gb is outside 1-17 (Oracle's free limit is 20 GB, and a prune needs room for its copies)."
cap=$(( max_gb * 1000000000 ))   # Oracle says "GB"; decimal is the smaller reading

# Oracle wants its own region name and path-style URLs on this endpoint.
r() { restic -o s3.bucket-lookup=path -o s3.region="${AWS_DEFAULT_REGION:?set AWS_DEFAULT_REGION}" "$@"; }

exec 9>/run/edytlab-backup.lock
flock -n 9 || fail "another backup is still running."

# First run creates the repository (a config and a key object).
r cat config >/dev/null 2>&1 || r init

# Each store has one writer, holding a lock file under shared/locks/; a
# snapshot taken mid-write can catch a half-written file. The store's own
# writes replace whole files by rename (crates/session/src/store.rs), so a
# snapshot sees the old or the new file, not a torn one [Likely; recheck once
# #1197 settles the backup design]. Previews and auditions are rebuildable,
# and locks/ holds only the server's empty lock files (#1409).
excl=(--exclude "$DATA_DIR/**/.audiograph/previews"
      --exclude "$DATA_DIR/**/.audiograph/auditions"
      --exclude "$DATA_DIR/u/*/uploads"
      --exclude "$DATA_DIR/staging"
      --exclude "$DATA_DIR/locks")

# Thinning first, so it frees room before tonight's size check. Every
# snapshot taken more than 29 days ago (by the clock, not relative to the
# newest snapshot, so a run of failed nights cannot keep old ones) is
# forgotten; --max-unused 0 repacks every pack holding forgotten data, so it
# leaves the bucket; the copies a repack writes before deleting are capped
# at 2 GB.
cutoff=$(( $(date -u +%s) - 29 * 86400 ))
old=()
while read -r id t; do
  [ "$(date -u -d "$t" +%s)" -lt "$cutoff" ] && old+=("$id")
done < <(r snapshots --json | jq -r '.[] | "\(.id) \(.time)"')
[ ${#old[@]} = 0 ] || r forget "${old[@]}"
r prune --max-unused 0 --max-repack-size 2G
# Proof: a dry run must find nothing left to remove. If the cap left some,
# fail (the alert fires); the next nights continue the repack.
left=$(r prune --dry-run --max-unused 0 2>&1 | sed -n 's/^unused size after prune: *\([0-9.]*\) .*/\1/p')
case "$left" in
  0|0.000) ;;
  *) fail "forgotten data is still in the bucket after tonight's prune (${left:-unknown}); deleted accounts may outlive 30 days until it is repacked." ;;
esac

# The size check. stored = what the repository holds now (compressed,
# measured within 0.1% of the bucket's object sizes); new = what tonight
# would add (uncompressed in restic 0.16, so an over-estimate). Room is kept
# for the next prune's copies (2 GB) and 2% for pack headers, indexes and
# snapshots.
stored=$(r stats --mode raw-data --json | jq -er '.total_size')
new=$(r backup --dry-run --json "$DATA_DIR" "${excl[@]}" \
  | jq -er 'select(.message_type == "summary") | .data_added')
need=$(( stored + new + stored / 50 + 2000000000 ))
gb() { awk -v b="$1" 'BEGIN { printf "%.2f GB", b / 1e9 }'; }
if [ "$need" -gt "$cap" ]; then
  fail "not backing up: the bucket holds $(gb "$stored"), tonight would add up to $(gb "$new"), and with room for a prune that is $(gb "$need"), over BACKUP_MAX_GB=$max_gb (Oracle's free limit is 20 GB). Nothing was sent. Move backups to a bigger target before more users arrive." 10
fi

r backup "$DATA_DIR" --tag nightly "${excl[@]}"
echo "edytlab-backup: bucket at about $(gb "$(( stored + new ))") of the $max_gb GB cap"

# Read back a sample once a week, so a broken repository is found early.
if [ "$(date -u +%u)" = 7 ]; then
  r check --read-data-subset=5%
fi
