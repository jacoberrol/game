#!/usr/bin/env bash
# Tests setup, deploy, backup and restore with the real game and a real systemd, in a container
# like the shared server. Only ssh is a stand-in: it runs commands in the container. Needs Docker.
set -euo pipefail
cd "$(dirname "$0")/../.."

work=$(mktemp -d)
box=game-server-test-$$
trap 'docker rm --force --volumes "$box" >/dev/null 2>&1; docker rmi game-server-test >/dev/null 2>&1; rm -rf "$work"' EXIT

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
# Everything the world holds, as text. Not who may join, because the bot needs a code each time.
world() { on sqlite3 -readonly /var/lib/game/world.db .dump | grep -v -e 'INTO invites' -e 'INTO accounts'; }
pid() { on systemctl show --property MainPID --value game; }
version() { on readlink /opt/game/current; }
invite() {
  on runuser -u game -- /opt/game/current/game-server invite "$@" --world /var/lib/game/world.db
}
build_something() {
  local port
  port=$(docker port "$box" 8000 | head -n 1)
  # The bot keeps no token, so later it needs a code for the name that it had before.
  { invite new --name bot-1 2>/dev/null || invite new; } | sed -n 1p >"$work/code"
  target/debug/game-bot --url "ws://$port/play" --invite --build --duration 6 <"$work/code" ||
    die "the bot could not play"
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
# Makes a version from a program, as if somebody had built it.
fake() {
  mkdir -p "$work/$1/tools"
  cp -R tools/server "$work/$1/tools/"
  printf '#!/bin/sh\necho game-server\n' >"$work/$1/tools/server/build.sh"
  cat >"$work/$1/game-server"
  chmod +x "$work/$1/game-server"
  git -C "$work/$1" init --quiet
  git -C "$work/$1" -c user.name=test -c user.email= commit --quiet --allow-empty --message "$1"
}
is_booted() { on systemctl show --property SystemState | grep -E 'running|degraded'; }

step "Set up and deploy"
wait_until is_booted
tools/server/setup.sh box 0.0.0.0:8000
tools/server/deploy.sh box
if target/debug/game-bot --url "ws://$(docker port "$box" 8000 | head -n 1)/play" --duration 1; then
  die "a bot without a login could play"
fi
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
[ "$(world)" != "$saved" ] || die "the game does not use the restored world"
[ "$(on stat --format %a /var/lib/game)" = 750 ] || die "everyone can read the world"
saved=$(world)

step "A broken version gives way to the one before, with its world"
fake broken <<'BROKEN'
#!/usr/bin/env bash
[ "$1" != --version ] || { echo 'a warning' >&2; exit 0; }
sqlite3 /var/lib/game/world.db 'DROP TABLE players; PRAGMA user_version = 99'
exit 1
BROKEN
if "$work/broken/tools/server/deploy.sh" box >"$work/output" 2>&1; then die "a broken version was deployed"; fi
cat "$work/output"
# The log keeps errors and other lines, in whatever order they come.
for text in '^a warning$' '^Backup: ' '^NOT DEPLOYED: ' '^The world that was there' '^Version .* runs again'; do
  grep -q "$text" "$work/output" || die "the output has no line with $text"
done
[ "$(version)" = "$first" ] || die "the version from before does not run"
[ "$(world)" = "$saved" ] || die "the world was not put back"
build_something

step "A real new version keeps the world"
saved=$(world)
tools/server/deploy.sh box
[ "$(version)" != "$first" ] || die "the new version does not run"
[ "$(world)" = "$saved" ] || die "the world changed"
build_something

step "The machine stops while a version with a newer world is checked"
saved=$(world)
good=$(version)
fake hanging <<'HANGING'
#!/usr/bin/env bash
[ "$1" != --version ] || exit 0
sqlite3 /var/lib/game/world.db 'CREATE TABLE newer (x); PRAGMA user_version = 99'
exec sleep 1000
HANGING
"$work/hanging/tools/server/deploy.sh" box &
deploying=$!
is_newer() { world | grep 'TABLE newer'; }
wait_until is_newer
docker kill "$box" >/dev/null
! wait "$deploying" || die "an interrupted deploy succeeded"
docker start "$box" >/dev/null
wait_until is_booted
! on systemctl is-active --quiet game || die "the unchecked version runs"
if on sudo game-admin release "$(basename "$good")"; then die "an old version met a newer world"; fi
if on sudo game-admin restore ''; then die "a restore without a name"; fi
if on sudo game-admin restore "$backup"; then die "a restore ran with the unchecked version"; fi
! on systemctl is-active --quiet game || die "the game runs"
on sudo game-admin undo
[ "$(version)" = "$good" ] || die "the version from before does not run"
[ "$(world)" = "$saved" ] || die "the world was not put back"
! on test -e /var/lib/game/next.db || die "the copy for going back is still there"
build_something
[ "$(world)" != "$saved" ] || die "the game does not use the world that was put back"

step "Backups and restores leave space for the game on a small disk"
on bash -c 'systemctl stop game && cp -a /var/lib/game /tmp/copy &&
  mount -t tmpfs -o size=100m tmpfs /var/lib/game && cp -a /tmp/copy/. /var/lib/game/ && systemctl start game'
wait_until answers
before=$(on ls /var/lib/game/backups)
if on sudo game-admin restore "$backup" >"$work/output" 2>&1; then die "a restore filled the disk"; fi
cat "$work/output"
grep -q "Too little space" "$work/output" || die "a restore does not say what is wrong"
if on sudo game-admin backup; then die "a backup filled the disk"; fi
process=$(pid)
if on sudo game-admin release "$(basename "$good")"; then die "a release filled the disk"; fi
[ "$(pid)" = "$process" ] || die "the game stopped for a release that has no space"
[ "$(on ls /var/lib/game/backups)" = "$before" ] || die "half a copy is left"
saved=$(world)
build_something
[ "$(world)" != "$saved" ] || die "the game cannot save"
echo "Everything works"
