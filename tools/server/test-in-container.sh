#!/usr/bin/env bash
# Tests setup, deploy, backup and restore with the real game and a real systemd, in a container
# like the shared server. Only ssh is a stand-in: it runs commands in the container. Needs Docker.
set -euo pipefail
cd "$(dirname "$0")/../.."

work=$(mktemp -d)
box=game-server-test-$$
trap 'docker rm --force --volumes "$box" >/dev/null 2>&1; rm -rf "$work"' EXIT

cargo build --locked -p game-bot
tools/server/build.sh >/dev/null

# What a fresh machine has. The masked services would try to change the machine below.
docker build --quiet --tag game-server-test - <<'DOCKERFILE'
FROM ubuntu:24.04@sha256:541f4bc68ba6724c7bbf055e3f8e9fd1be134f690a5521a22e7904249ed82f09
RUN apt-get update && apt-get install --yes --no-install-recommends systemd systemd-sysv sudo ca-certificates \
  && systemctl mask systemd-binfmt.service proc-sys-fs-binfmt_misc.automount systemd-sysctl.service \
  && useradd --create-home jake && echo 'jake ALL=(ALL) NOPASSWD: ALL' >/etc/sudoers.d/jake
STOPSIGNAL SIGRTMIN+3
CMD ["/sbin/init"]
DOCKERFILE
docker run --detach --name "$box" --cap-add SYS_ADMIN --security-opt seccomp=unconfined \
  --security-opt apparmor=unconfined --security-opt writable-cgroups=true --cgroupns private \
  --tmpfs /run --tmpfs /run/lock --publish 127.0.0.1::8000 game-server-test >/dev/null

mkdir "$work/bin"
cat >"$work/bin/ssh" <<STUB
#!/usr/bin/env bash
shift
exec docker exec --interactive --user jake "$box" bash -c "\$*"
STUB
chmod +x "$work/bin/ssh"
export PATH=$work/bin:$PATH

step() { echo "== $*"; }
die() {
  echo "FAIL: $*" >&2
  docker exec "$box" journalctl --no-pager --lines 40 >&2 || true
  exit 1
}
on() { docker exec "$box" "$@"; }
# Everything the world holds, as text.
world() { on sqlite3 -readonly /var/lib/game/world.db .dump; }
pid() { on systemctl show --property MainPID --value game; }
version() { on readlink /opt/game/current; }
build_something() {
  local port
  port=$(docker port "$box" 8000 | head -n 1)
  target/debug/game-bot --url "ws://$port/play" --build --duration 6 || die "the bot could not play"
  # The game saves every second.
  sleep 3
}
wait_until() {
  for _ in $(seq 60); do
    if "$@" >/dev/null 2>&1; then return; fi
    sleep 1
  done
  die "waited too long for: $*"
}
answers() {
  [ "$(on curl -s -o /dev/null -w '%{http_code}' --max-time 1 -H 'Connection: Upgrade' \
    -H 'Upgrade: websocket' -H 'Sec-WebSocket-Version: 13' \
    -H 'Sec-WebSocket-Key: Z2FtZS1oZWFsdGgtY2hrIQ==' http://127.0.0.1:8000/play)" = 101 ]
}
is_booted() { on systemctl show --property SystemState | grep -E 'running|degraded'; }

step "Set up and deploy"
wait_until is_booted
tools/server/setup.sh box 0.0.0.0:8000
tools/server/deploy.sh box
build_something
first=$(version)

step "A stop with SIGTERM saves everything"
on systemctl stop game
[ "$(on systemctl show --property Result --value game)" = success ] || die "the stop was not clean"
! on test -e /var/lib/game/world.db-wal || die "a stop left something unsaved"
[ "$(world | grep -c 'INTO chunks')" -gt 0 ] || die "nothing the bot built is saved"
on systemctl start game
wait_until answers

step "It starts again after a crash"
before=$(pid)
on kill -KILL "$before"
wait_until answers
[ "$(pid)" != "$before" ] || die "the game did not crash"

step "It starts again with the machine, and so does the timer"
docker restart "$box" >/dev/null
wait_until answers
on systemctl is-active --quiet game-backup.timer || die "the timer does not run"

step "The hourly backup works while the game runs, and a restore brings it back"
# Nobody plays, so the world does not change.
on systemctl start game-backup.service
backup=$(on ls /var/lib/game/backups | grep hourly | tail -n 1)
saved=$(world)
build_something
[ "$(world)" != "$saved" ] || die "the bot changed nothing"
on sudo game-admin restore "$backup"
[ "$(world)" = "$saved" ] || die "the restored world is different"
build_something
saved=$(world)

step "A broken version gives way to the one before, with its world"
# A copy of the scripts whose build is a program that changes the world and then ends.
mkdir -p "$work/broken/tools"
cp -R tools/server "$work/broken/tools/"
cat >"$work/broken/tools/server/build.sh" <<'BUILD'
#!/usr/bin/env bash
echo broken/game-server
BUILD
mkdir "$work/broken/broken"
cat >"$work/broken/broken/game-server" <<'BROKEN'
#!/usr/bin/env bash
[ "$1" != --version ] || exit 0
sqlite3 /var/lib/game/world.db 'DROP TABLE players; PRAGMA user_version = 99'
exit 1
BROKEN
chmod +x "$work/broken/broken/game-server"
git -C "$work/broken" init --quiet
git -C "$work/broken" -c user.name=test -c user.email= commit --quiet --allow-empty --message broken
if "$work/broken/tools/server/deploy.sh" box; then die "a broken version was deployed"; fi
[ "$(version)" = "$first" ] || die "the version from before does not run"
[ "$(world)" = "$saved" ] || die "the world was not put back"
build_something

step "A real new version keeps the world"
saved=$(world)
tools/server/deploy.sh box
[ "$(version)" != "$first" ] || die "the new version does not run"
[ "$(world)" = "$saved" ] || die "the world changed"
build_something
echo "Everything works"
