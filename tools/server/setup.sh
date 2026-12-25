#!/usr/bin/env bash
# Prepares a server for tools/server/deploy.sh. Needed once; running it again only changes the
# listen address. See docs/deploy.md.
set -euo pipefail

if [ $# -ne 2 ] || [[ $1 != [!-]* ]] || ! [[ $2 =~ ^[][0-9a-fA-F.:]+:[0-9]+$ ]]; then
  echo "Usage: tools/server/setup.sh <ssh host> <listen address>, for example game 0.0.0.0:8000" >&2
  exit 2
fi

# The quotes are for the shell of the server, because of the brackets in an IPv6 address.
ssh "$1" sudo -n bash -s -- "'$2'" <<'REMOTE'
set -euo pipefail
if [ ! -d /run/systemd/system ]; then
  echo "This server does not run systemd, which starts the game and its backups. Nothing was changed." >&2
  exit 1
fi
apt-get update --quiet=2 </dev/null
# D-Bus is for systemd-run. A small system may not have it.
DEBIAN_FRONTEND=noninteractive \
  apt-get install --quiet=2 --yes --no-install-recommends sqlite3 curl dbus </dev/null >/dev/null
systemctl start dbus.socket
id game >/dev/null 2>&1 ||
  useradd --system --user-group --home-dir /var/lib/game --shell /usr/sbin/nologin game
install -d -m 755 /opt/game/releases
install -d -m 750 -o game -g game /var/lib/game /var/lib/game/backups
echo "GAME_LISTEN=$1" >/etc/game.env
ln -sfn /opt/game/current/game-admin /usr/local/bin/game-admin
echo "Ready. Next: tools/server/deploy.sh"
REMOTE
