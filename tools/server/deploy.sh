#!/usr/bin/env bash
# Builds the server and puts it on a machine that tools/server/setup.sh prepared. If the new
# version is not healthy, the version and the world from before run again.
set -euo pipefail

if [ $# -ne 1 ] || [[ $1 != [!-]* ]]; then
  echo "Usage: tools/server/deploy.sh <ssh host>" >&2
  exit 2
fi
host=$1
cd "$(dirname "$0")/../.."

server=$(tools/server/build.sh)

version=$(date -u +%Y%m%dT%H%M%SZ)-$(git describe --always --dirty)
folder=/opt/game/releases/$version
echo "Copying version $version"
# The first two settings keep macOS from adding things of its own.
COPYFILE_DISABLE=1 tar -cz --no-xattrs -C "$(dirname "$server")" "$(basename "$server")" \
  -C "$PWD/tools/server" game-admin game.service game-backup.service game-backup.timer |
  ssh "$host" "
    if [ \$(df -Pk /opt/game | awk 'NR == 2 { print \$4 }') -lt 204800 ]; then
      echo 'Less than 200 MB are free on the server. Nothing was changed' >&2
      exit 1
    fi
    sudo -n mkdir -m 755 $folder &&
      { sudo -n tar -xz --no-same-owner -C $folder || { sudo -n rm -r $folder; exit 1; }; }"

echo "Starting it. This usually takes less than a minute"
ssh "$host" "sudo -n $folder/game-admin release $version"
