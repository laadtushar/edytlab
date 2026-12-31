#!/usr/bin/env bash
# One-time setup of a fresh Ubuntu 24.04 VM (arm64 or amd64), run as root on
# the host. Idempotent: running it again changes nothing that is in place.
#
#   curl/scp this file to the host, then: sudo bash provision.sh
set -euo pipefail
# The timers' files are found beside this one, wherever it is run from.
cd "$(dirname "$0")"

# Docker Engine and Compose from Docker's apt repository.
if ! command -v docker >/dev/null; then
  apt-get update
  apt-get install -y ca-certificates curl
  install -m 0755 -d /etc/apt/keyrings
  curl -fsSL --proto =https --tlsv1.2 https://download.docker.com/linux/ubuntu/gpg -o /etc/apt/keyrings/docker.asc
  echo "deb [arch=$(dpkg --print-architecture) signed-by=/etc/apt/keyrings/docker.asc] \
https://download.docker.com/linux/ubuntu $(. /etc/os-release; echo "$VERSION_CODENAME") stable" \
    > /etc/apt/sources.list.d/docker.list
  apt-get update
  apt-get install -y docker-ce docker-ce-cli containerd.io docker-compose-plugin
fi
apt-get install -y restic jq curl unattended-upgrades ufw
# Ubuntu's security updates, daily and unattended (the image may ship with
# them on; make sure). Docker's own repository is not covered: README,
# "Updating images and packages".
printf 'APT::Periodic::Update-Package-Lists "1";\nAPT::Periodic::Unattended-Upgrade "1";\n' \
  > /etc/apt/apt.conf.d/20auto-upgrades

# Logs: one store, the journal, and nothing in it past 30 days (the owner's
# choice, 23 Dec 2026). rsyslog would keep second copies (syslog, auth.log,
# ufw.log) for up to five weeks, so it goes, with what it wrote. Docker's
# default log driver is the journal too, for any container compose does not
# name. logs/edytlab-logs.sh deletes older lines daily, by the clock.
if [ -f ./logs/edytlab-logs.sh ]; then
  install -D -m 644 logs/journald-edytlab.conf /etc/systemd/journald.conf.d/edytlab.conf
  systemctl restart systemd-journald
  if dpkg -s rsyslog >/dev/null 2>&1; then
    apt-get purge -y rsyslog
    rm -f /var/log/syslog* /var/log/auth.log* /var/log/kern.log* /var/log/ufw.log* \
          /var/log/mail.log* /var/log/user.log* /var/log/cron.log*
  fi
  # Only root writes /var/log (Ubuntu ships it root:syslog 775 for rsyslog),
  # so no other account can plant a link where edytlab-logs.sh writes.
  chown root:root /var/log; chmod 755 /var/log
  # A flood from the containers is rate-limited at the journal, so it cannot
  # push 30 days of sshd and firewall records out of the 1 GB cap: about 100
  # lines per 10 minutes, about 380 MB a month at most
  # (logs/docker-log-limit.conf, README, Logs).
  restart_docker=''
  log_limit=/etc/systemd/system/docker.service.d/edytlab-log-limit.conf
  if ! cmp -s logs/docker-log-limit.conf "$log_limit"; then
    install -D -m 644 logs/docker-log-limit.conf "$log_limit"; systemctl daemon-reload; restart_docker=1
  fi
  if [ ! -e /etc/docker/daemon.json ]; then
    install -d -m 755 /etc/docker
    printf '{ "log-driver": "journald" }\n' > /etc/docker/daemon.json
    restart_docker=1
  elif ! jq -e '."log-driver" == "journald"' /etc/docker/daemon.json >/dev/null; then
    echo "set \"log-driver\": \"journald\" in /etc/docker/daemon.json by hand" >&2
  fi
  [ -z "$restart_docker" ] || systemctl restart docker
  install -m 755 logs/edytlab-logs.sh /usr/local/sbin/
  install -m 644 logs/edytlab-logs.service logs/edytlab-logs.timer /etc/systemd/system/
  systemctl daemon-reload
  systemctl enable --now edytlab-logs.timer
fi

# Firewall: SSH, HTTP, HTTPS (and QUIC). Oracle and AWS also need the same
# ports open in their own security list / security group.
ufw allow OpenSSH; ufw allow 80/tcp; ufw allow 443/tcp; ufw allow 443/udp
ufw --force enable

# The server's own system user. The container runs as uid 65532 (the image's
# `nonroot`); naming it on the host makes it a dedicated account that no other
# service uses (security review).
getent passwd 65532 >/dev/null || useradd --system --uid 65532 --user-group \
  --no-create-home --home-dir /srv/edytlab/data --shell /usr/sbin/nologin edytlab

# Folders. The data folder belongs to the server alone, 0700: nothing else
# on the host shares it or writes to it (uploaded-file loading relies on the
# server being the only writer of users' store folders). The nightly backup
# reads it as root and never writes; a restore runs with the server stopped.
install -d -m 755 -o root -g root /srv/edytlab/app /srv/edytlab/app/sites /srv/edytlab/web /srv/edytlab/models /srv/edytlab/resources /srv/edytlab/check
install -d -m 700 -o 65532 -g 65532 /srv/edytlab/data
chmod 700 /srv/edytlab/data
install -d -m 750 /etc/edytlab

# The API-key encryption key: generated here once, never in the data folder
# or its backups. Copy it offline (password manager). Losing it makes every
# stored user API key unreadable; users would have to enter them again.
if [ ! -f /etc/edytlab/server.key ]; then
  # Format (#1185): one `<key-id> <base64 of 32 random bytes>` per line; the
  # first line seals new data keys. Rotate by adding a new first line,
  # running the server once with --rewrap-secrets, then removing the old line.
  umask 077; printf 'k%s %s\n' "$(date +%Y%m%d)" "$(head -c 32 /dev/urandom | base64 -w0)" > /etc/edytlab/server.key
  chown 65532:65532 /etc/edytlab/server.key; chmod 400 /etc/edytlab/server.key
  echo "NEW KEY at /etc/edytlab/server.key: copy it offline now."
fi

# The Supabase secret key (account deletion): paste it in by hand.
if [ ! -f /etc/edytlab/supabase-secret.key ]; then
  install -m 600 -o 65532 -g 65532 /dev/null /etc/edytlab/supabase-secret.key
  echo "paste the Supabase secret key into /etc/edytlab/supabase-secret.key (stays chmod 600)"
fi

# Alerts (journal, SSH login banner, and mail through Resend once
# /etc/edytlab/alert.env exists): the data disk at 50%, and any failed
# backup. The disk check needs nothing else, so it starts now.
if [ -f ./alert/edytlab-alert.sh ]; then
  install -m 755 alert/edytlab-alert.sh /usr/local/sbin/
  install -m 644 alert/edytlab-disk.service alert/edytlab-disk.timer 'alert/edytlab-alert@.service' /etc/systemd/system/
  systemctl daemon-reload
  systemctl enable --now edytlab-disk.timer
  [ -f /etc/edytlab/alert.env ] \
    || echo "alerts go to the journal and the login banner; for mail, write /etc/edytlab/alert.env (alert/edytlab-alert.sh says how)"
fi

# Nightly backup units (the script reads /etc/edytlab/backup.env).
if [ -f ./backup/edytlab-backup.sh ]; then
  install -m 755 backup/edytlab-backup.sh /usr/local/sbin/
  install -m 644 backup/edytlab-backup.service backup/edytlab-backup.timer /etc/systemd/system/
  systemctl daemon-reload
  [ -f /etc/edytlab/backup.env ] && systemctl enable --now edytlab-backup.timer \
    || echo "write /etc/edytlab/backup.env, then: systemctl enable --now edytlab-backup.timer"
fi
for part in logs/edytlab-logs.sh alert/edytlab-alert.sh backup/edytlab-backup.sh; do
  [ -f "$part" ] || echo "WARNING: $part is not beside provision.sh, so its timer was not set up: copy the whole deploy folder (scp -r deploy host:)"
done
echo "provisioned; next: models into /srv/edytlab/models, .env into /srv/edytlab/app, deploy.sh"
