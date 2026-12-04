#!/bin/sh
set -e
if ! getent passwd armaxsync >/dev/null; then
  useradd --system --home-dir /var/lib/armaxsync --create-home --shell /usr/sbin/nologin armaxsync
fi
# Only set owners on folders this script creates: on an upgrade the service may
# run as another user (a drop-in with User=), and taking its data folder away
# would stop it from starting.
if [ ! -d /var/lib/armaxsync ]; then
  mkdir -p /var/lib/armaxsync
  chown armaxsync:armaxsync /var/lib/armaxsync
fi
if [ ! -d /var/lib/armaxsync/update ]; then
  mkdir -p /var/lib/armaxsync/update
  chown --reference=/var/lib/armaxsync /var/lib/armaxsync/update
fi
mkdir -p /etc/armaxsync
if [ ! -f /etc/armaxsync/config.toml ]; then
  /usr/bin/armaxsync-server example-config | sed 's#^data_dir = .*#data_dir = "/var/lib/armaxsync"#' > /etc/armaxsync/config.toml
fi
if [ -d /run/systemd/system ]; then
  systemctl daemon-reload >/dev/null 2>&1 || true
  # One-click updates from the admin UI.
  systemctl enable --now armaxsync-server-update.path >/dev/null 2>&1 || true
  # Package upgrade: restart a running server on the new binary.
  if systemctl is-active --quiet armaxsync-server.service; then
    systemctl restart armaxsync-server.service || true
  fi
fi
echo "armaxsync-server installed: edit /etc/armaxsync/config.toml, then: systemctl enable --now armaxsync-server"
