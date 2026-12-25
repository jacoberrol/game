#!/usr/bin/env bash
# Tests the scripts in tools/server with stand-ins for everything outside them, such as ssh,
# systemd and the build. Only the worlds are real. tools/server/test-in-container.sh tests the
# rest with a real systemd and the real game.
set -uo pipefail
cd "$(dirname "$0")/.."

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
export HOST=$work/host SQLITE=$(command -v sqlite3) PATH=$work/bin:$PATH
state=$HOST/var/lib/game
world=$state/world.db
mkdir -p "$work/bin" "$work/repo/tools" "$state/backups" "$HOST"/{run,var/log,etc/systemd/system}
cp -R tools/server "$work/repo/tools/"
# The scripts name absolute paths on the server.
sed -E "s#(/opt/game|/var/l|/etc/|/run/)#$HOST\1#g" tools/server/game-admin >"$work/repo/tools/server/game-admin"
echo GAME_LISTEN=0.0.0.0:8000 >"$HOST/etc/game.env"

stub() {
  { echo '#!/usr/bin/env bash' && cat; } >"$work/bin/$1"
  chmod +x "$work/bin/$1"
}
stub ssh <<<'shift; exec bash -c "${*//\/opt\/game/$HOST/opt/game}"'
stub sudo <<<'shift; exec "$@"'
stub runuser <<<'shift 3; exec "$@"'
stub id <<<'echo 0'
stub git <<<'echo "$VERSION"'
stub sleep </dev/null
stub sync </dev/null
stub journalctl </dev/null
stub systemd-run <<'STUB'
while [[ $1 != /* ]]; do shift; done
"$@" >>"$HOST/var/log/game-admin.log" 2>&1
STUB
# "Builds" a game that changes the world when it starts, like a new version may.
stub docker <<'STUB'
[ "$VERSION" != unbuildable ] || exit 1
mkdir -p target/server/release
cat >target/server/release/game-server <<GAME
#!/usr/bin/env bash
[ "\$1" != --version ] || exit 0
sqlite3 "$HOST/var/lib/game/world.db" "CREATE TABLE IF NOT EXISTS world (seen);
  INSERT INTO world SELECT 'new' WHERE NOT EXISTS (SELECT 1 FROM world);
  UPDATE world SET seen = seen || ' $VERSION'"
[ $VERSION = crashing ] || echo $VERSION >"$HOST/running"
GAME
chmod +x target/server/release/game-server
STUB
stub systemctl <<'STUB'
case "$*" in
  start*)
    echo start >>"$HOST/events"
    # The conditions in game.service.
    [ -e "$HOST/var/lib/game/restoring" ] && exit
    [ -e "$HOST/opt/game/unfinished" ] && [ ! -e "$HOST/run/game-releasing" ] && exit
    "$HOST/opt/game/current/game-server"
    ;;
  stop*) echo stop >>"$HOST/events" && rm -f "$HOST/running" ;;
  is-active*game-admin) exit 1 ;;
  is-active*) [ -e "$HOST/running" ] ;;
  show*) echo 42 ;;
esac
STUB
stub curl <<'STUB'
[ "$(cat "$HOST/running")" = deaf ] && printf 200 || printf 101
exit 28
STUB
stub sqlite3 <<'STUB'
if [[ $* == *VACUUM* ]]; then
  echo backup >>"$HOST/events"
  case ${BACKUP:-} in
    fails) exit 1 ;;
    damaged)
      all=$*
      file=${all##*VACUUM INTO \'}
      echo damaged >"${file%\'}"
      exit
      ;;
  esac
fi
exec "$SQLITE" "$@"
STUB

# With DISK=full, a copy ends in the middle. With DISK=low, there is little space.
stub cp <<'STUB'
if [ "${DISK:-}" = full ] && [[ $* == *.partial ]]; then
  echo half >"${!#}"
  exit 1
fi
exec /bin/cp "$@"
STUB
stub df <<'STUB'
[ "${DISK:-}" = low ] && free=90000 || free=900000
printf 'Filesystem 1024-blocks Used Available Capacity Mounted\ndisk 1000000 1 %s 1%% /\n' $free
STUB

failed=0
check() {
  if [ "$2" = "$3" ]; then return; fi
  echo "FAIL: $1: expected '$2', got '$3'"
  failed=1
}
# Tries to deploy a version, and shows whether it worked and what the server did.
deploy() {
  rm -f "$HOST/events"
  VERSION=$1 "$work/repo/tools/server/deploy.sh" somewhere >"$work/output" 2>&1 && echo -n "deployed:" || echo -n "failed:"
  [ ! -e "$HOST/events" ] || tr '\n' ' ' <"$HOST/events" | sed 's/^/ /; s/ $//'
}
admin() { "$HOST/opt/game/current/game-admin" "$@" 2>&1; }
running() { cat "$HOST/running" 2>&1; }
seen() { "$SQLITE" "$1" "SELECT seen FROM world"; }

check "the first deploy needs no backup" "deployed: start" "$(deploy one)"
check "the first version runs" one "$(running)"
check "the next one stops the game before the backup" "deployed: stop backup start" "$(deploy two)"
check "the next version runs" two "$(running)"
check "it has the same world" "new one two" "$(seen "$world")"
backup=$(ls "$state/backups")
check "the backup is from before" "new one" "$(seen "$state/backups/$backup")"

check "a failed build does not touch the server" "failed:" "$(deploy unbuildable)"
for reason in fails damaged; do
  "$SQLITE" "$world" "UPDATE world SET seen = 'valuable'"
  check "without a good backup nothing new starts" "failed: stop backup start" "$(BACKUP=$reason deploy three)"
  check "the version from before runs after a backup that $reason" two "$(running)"
  check "its world is the same" "valuable two" "$(seen "$world")"
  check "no bad backup is left" "$backup" "$(ls "$state/backups")"
done

for version in crashing deaf; do
  "$SQLITE" "$world" "UPDATE world SET seen = 'valuable'"
  rm -rf "$state/replaced"
  check "a $version version is stopped" "failed: stop backup start stop start" "$(deploy $version)"
  check "the version from before runs instead of the $version one" two "$(running)"
  check "it has the world from before" "valuable two" "$(seen "$world")"
  check "the world of the $version version is kept" "valuable $version" "$(seen "$state"/replaced/*/world.db)"
  check "nothing is left to undo" 1 "$(admin undo >/dev/null; echo $?)"
done

"$SQLITE" "$world" "UPDATE world SET seen = 'ruined'"
rm -rf "$state/replaced"
admin restore nothing.db >/dev/null
check "a backup that does not exist is refused" 1 $?
check "the world stays" ruined "$(seen "$world")"
echo damaged >"$state/backups/damaged.db"
admin restore damaged.db >/dev/null
check "a damaged backup is refused" "1 ruined two" "$? $(seen "$world") $(running)"
rm "$state/backups/damaged.db"
for disk in low full; do
  before=$(ls "$state/backups")
  rm -f "$HOST/events"
  DISK=$disk admin restore "$backup" >/dev/null
  check "a restore needs space, disk $disk" 1 $?
  check "the game does not stop for it" "ruined two" "$(seen "$world") $(running)$(cat "$HOST/events" 2>/dev/null)"
  check "no half copy is left, disk $disk" "$before" "$(ls "$state/backups")"
done
check "a backup leaves space for the game" "Too little space" "$(DISK=low admin backup | cut -c 1-16)"
before=$(ls "$HOST/opt/game/releases")
check "so does a new version" "failed:" "$(DISK=low deploy three)"
check "nothing of it is copied" "$before" "$(ls "$HOST/opt/game/releases")"
touch "$world-wal"
admin restore "$backup" >/dev/null
check "a restore works" 0 $?
check "it stops the game first" "stop start" "$(tr '\n' ' ' <"$HOST/events" | sed 's/ $//')"
check "the world of the backup is back" "new one two" "$(seen "$world")"
check "the replaced world is kept" ruined "$(seen "$state"/replaced/*/world.db)"
check "its newest changes moved with it" 0 "$(find "$state" -maxdepth 1 -name '*-wal' | wc -l | tr -d ' ')"

# A power failure in the middle of a restore leaves this.
mv "$world" "$state/backups/restored.partial" && touch "$state/restoring"
check "nothing is deployed after half a restore" "failed:" "$(deploy three)"
admin restore "$backup" >/dev/null
check "the restore can be repeated" "0 new one two" "$? $(seen "$world")"

# The machine stops while a new version is checked.
stub curl <<'STUB'
[ "$(cat "$HOST/running")" != three ] || { kill -KILL $(cat "$HOST/release") && sleep 1; }
printf 101
STUB
stub systemd-run <<'STUB'
while [[ $1 != /* ]]; do shift; done
"$@" >>"$HOST/var/log/game-admin.log" 2>&1 &
echo $! >"$HOST/release"
wait $!
STUB
check "a release is interrupted" "failed: stop backup start" "$(deploy three)"
rm -rf "$HOST/running" "$HOST/run/"* "$state/replaced"
systemctl start game
check "the unchecked version does not start after that" "" "$(cat "$HOST/running" 2>/dev/null)"
"$SQLITE" "$world" "UPDATE world SET seen = seen || ' built'"
check "nothing else is deployed" "failed:" "$(deploy two)"
check "it says what to do" "Nothing was changed now. First run: sudo game-admin undo" "$(tail -n 1 "$work/output")"
check "nothing is restored" "First run: sudo game-admin undo" "$(admin restore "$backup" | grep -o 'First.*')"
DISK=full admin undo >/dev/null
check "an undo that fails" "1 " "$? $(cat "$HOST/running" 2>/dev/null)"
admin undo >"$work/output"
check "can be repeated" "0 two" "$? $(running)"
check "it brings the world back" "new one two" "$(seen "$world" | cut -c 1-11)"
check "that has nothing of the version" 0 "$(seen "$world" | grep -c three)"
check "what was built is kept" 1 "$(seen "$state"/replaced/*/world.db | grep -c 'three built')"
check "it says where" 1 "$(grep -c "$state/replaced/" "$work/output")"
check "the next version can come" "deployed: stop backup start" "$(deploy four)"

# Hourly backups of 20 days, from before today, and 12 deploys.
rm "$state/backups"/*
for day in $(seq -w 1 20); do
  for hour in $(seq -w 0 23); do touch "$state/backups/202001${day}T${hour}0000Z-hourly.db"; done
done
for hour in $(seq -w 1 12); do touch "$state/backups/20200101T${hour}3000Z-deploy.db"; done
touch "$state/backups/20200101T000000Z-manual.db"
new=$(admin backup hourly)
left=$(ls "$state/backups")
check "24 hourly backups and older days are left" 36 "$(grep -c hourly <<<"$left")"
check "14 days are left" 14 "$(grep hourly <<<"$left" | cut -c 1-8 | sort -u | wc -l | tr -d ' ')"
check "the last one of a day stays" 20200108T230000Z-hourly.db "$(head -n 12 <<<"$left" | tail -n 1)"
check "10 from deploys are left" 10 "$(grep -c deploy <<<"$left")"
check "one made by hand stays" 1 "$(grep -c manual <<<"$left")"
check "the newest stays" 1 "$(grep -c "$new" <<<"$left")"

[ "$failed" = 0 ] || cat "$work/output"
exit "$failed"
