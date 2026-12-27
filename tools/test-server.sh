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
mkdir -p "$work/bin" "$work/repo/tools" "$state/backups" "$HOST"/{run,var/log,etc/systemd/system,opt/game/releases}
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
stub runuser <<<'shift 3; USER_NOW=game exec "$@"'
stub id <<<'echo "${USER_NOW:-root}"'
stub git <<<'echo "$VERSION"'
stub sleep </dev/null
# A second passes each time that somebody looks at the clock, unless a test sets the next times.
stub date <<'STUB'
[ "$*" != +%s ] || { echo 0; exit; }
if [ -s "$HOST/times" ]; then
  head -n 1 "$HOST/times"
  sed -i.old 1d "$HOST/times"
else
  echo tick >>"$HOST/ticks"
  printf '20300101T%06dZ\n' "$(wc -l <"$HOST/ticks")"
fi
STUB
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
# The disk is full after the crash.
[ $VERSION = crashing ] && touch "$HOST/full" || echo $VERSION >"$HOST/running"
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

# With DISK=full or after a crash, a copy ends in the middle. With DISK=low, there is little space,
# and with DISK=tight, there is enough for two copies of the world.
stub cp <<'STUB'
if { [ "${DISK:-}" = full ] || [ -e "$HOST/full" ]; } && [[ $* == *.partial ]]; then
  echo half >"${!#}"
  exit 1
fi
exec /bin/cp "$@"
STUB
stub mkdir <<<'[ -e "$HOST/full" ] && [ ! -d "${!#}" ] && exit 1; exec /bin/mkdir "$@"'
stub df <<'STUB'
case ${DISK:-} in low) free=90000 ;; tight) free=310000 ;; *) free=900000 ;; esac
printf 'Filesystem 1024-blocks Used Available Capacity Mounted\ndisk 1000000 1 %s 1%% /\n' $free
STUB
stub du <<<'[ "${DISK:-}" = tight ] && size=102400 || size=8; echo "$size total"| tr " " "\t"'
# With MOVE=fails, the new world does not get to its place.
stub mv <<<'[ "${MOVE:-}" = fails ] && [[ $* == */next.db\ * ]] && exit 1; exec /bin/mv "$@"'

failed=0
check() {
  if [ "$2" = "$3" ]; then return; fi
  echo "FAIL: $1: expected '$2', got '$3'"
  failed=1
}
# Tries to deploy a version, and shows whether it worked and what the server did.
deploy() {
  rm -f "$HOST/events" "$HOST/full"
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
check "the copy for going back is gone" "" "$(find "$HOST" -name 'next.*')"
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

for disk in full tight; do
  [ $disk = full ] && did=" stop backup start" || did=""
  check "without space to go back nothing new starts, disk $disk" "failed:$did" "$(DISK=$disk deploy three)"
  check "the version from before runs, disk $disk" two "$(running)"
  check "no half copy is left of it" "" "$(find "$HOST" -name '*.partial' -o -name 'next.*')"
done

for version in crashing deaf; do
  "$SQLITE" "$world" "UPDATE world SET seen = 'valuable'"
  rm -rf "$state/replaced"
  check "a $version version is stopped" "failed: stop backup start stop start" "$(deploy $version)"
  check "the version from before runs instead of the $version one" two "$(running)"
  check "it has the world from before" "valuable two" "$(seen "$world")"
  check "the world of the $version version is kept" "valuable $version" "$(seen "$state"/replaced/*/world.db)"
  check "nothing is left to undo" 1 "$(admin undo >/dev/null; echo $?)"
  check "no copy is left of $version" "" "$(find "$HOST" -name '*.partial' -o -name 'next.*' -o -name unfinished -o -name game-releasing)"
done

"$SQLITE" "$world" "UPDATE world SET seen = 'ruined'"
rm -rf "$state/replaced"
rm -f "$HOST/events"
for argument in nothing.db '' ' ' none .. ../world.db "$backup"$'\n' '*' -h; do
  for command in restore release restore-now release-now prepare-world; do
    [ "$command $argument" != "prepare-world" ] || continue
    admin "$command" "$argument" >/dev/null && check "refused" "$command" "'$argument'"
  done
done
for command in '' restore release 'undo now' 'backup hourly' 'restore a b' replace-world remove-world nonsense; do
  admin $command >/dev/null && check "refused" fails "'$command'"
done
as_user() { USER_NOW=$1 admin "${@:2}"; }
for command in backup undo "restore $backup" "release x"; do
  check "only root may" "Use sudo" "$(as_user jake $command)"
done
check "the world stays" "ruined two" "$(seen "$world") $(running)"
check "nothing stopped the game" "" "$(cat "$HOST/events" 2>/dev/null)"
for argument in '' -oProxyCommand=x; do
  tools/server/deploy.sh "$argument" 2>/dev/null
  check "deploy.sh refuses the host '$argument'" 2 $?
  tools/server/setup.sh "$argument" 0.0.0.0:8000 2>/dev/null
  check "setup.sh refuses the host '$argument'" 2 $?
done
tools/server/setup.sh somewhere '' 2>/dev/null
check "setup.sh refuses an empty address" 2 $?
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
MOVE=fails admin restore "$backup" >/dev/null
check "a restore is interrupted" "1 " "$? $(cat "$HOST/running" 2>/dev/null)"
systemctl start game
check "the game does not start without its world" "" "$(cat "$HOST/running" 2>/dev/null)"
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
check "it says what to do" 1 "$(tail -n 1 "$work/output" | grep -c "First run: sudo .*/opt/game/releases/.*-two/game-admin undo")"
check "nothing is restored" 1 "$(admin restore "$backup" | grep -c "First run: sudo ")"
rm "$state/next.db"
DISK=full admin undo >/dev/null
check "an undo that has no space for a new copy" "1 " "$? $(cat "$HOST/running" 2>/dev/null)"
# As if only the release had been killed, and not the machine.
touch "$HOST/run/game-releasing"
MOVE=fails admin undo >"$work/output"
check "an undo that is interrupted" 1 $?
check "it says where the world is" 1 "$(grep -c "$state/replaced/2" "$work/output")"
systemctl start game
check "nothing starts before it is done" "" "$(cat "$HOST/running" 2>/dev/null)"
admin undo >"$work/output"
check "can be repeated" "0 two" "$? $(running)"
check "it brings the world back" "new one two" "$(seen "$world" | cut -c 1-11)"
check "that has nothing of the version" 0 "$(seen "$world" | grep -c three)"
check "what was built is kept" 1 "$(seen "$state"/replaced/*/world.db | grep -c 'three built')"
check "the next version can come" "deployed: stop backup start" "$(deploy four)"

# The first version ever fails: there is nothing to go back to.
rm -rf "$HOST/running" "$HOST/opt/game/current" "$HOST/etc/systemd/system"/* "$state/replaced"
mv "$world" "$work/world.db"
check "a first version that crashes" "failed: start stop" "$(deploy crashing)"
check "its world is kept" "new crashing" "$(seen "$state"/replaced/*/world.db)"
check "no world is left" 0 "$(ls "$state" | grep -c world.db)"
mv "$work/world.db" "$world"
check "a first version with a world from elsewhere" "failed: stop backup start stop" "$(deploy crashing)"
check "that world stays" 0 "$(seen "$world" | grep -c crashing)"
check "a first version that works" "deployed: stop backup start" "$(deploy five)"
"$SQLITE" "$world" "UPDATE world SET seen = 'valuable'"
rm -r "$HOST/opt/game/releases/"*-five
check "a crash without the files of the version before" "failed: stop backup start stop" "$(deploy crashing)"
check "leaves the world as it was" valuable "$(seen "$world")"
check "and nothing to undo" "" "$(ls "$HOST/opt/game" | grep unfinished)"
check "the next version works" "deployed: stop backup start" "$(deploy five)"
mv "$world" "$work/world.db"
check "a world that vanished is not replaced by a new one" "failed:" "$(deploy six)"
mv "$work/world.db" "$world"

# Two backups in the same second.
rm "$state/backups"/*
printf '%s\n' 20990101T00000{0,0,0,1}Z >"$HOST/times"
admin backup >/dev/null
seen "$world" >"$work/first"
"$SQLITE" "$world" "UPDATE world SET seen = 'later'"
admin backup >/dev/null
check "both are there" "20990101T000000Z-manual.db 20990101T000001Z-manual.db" "$(ls "$state/backups" | tr '\n' ' ' | sed 's/ $//')"
check "the first one is the same" "$(cat "$work/first")" "$(seen "$state/backups/20990101T000000Z-manual.db")"

# Hourly backups of 20 days, from before today, and 12 deploys.
rm "$state/backups"/*
for day in $(seq -w 1 20); do
  for hour in $(seq -w 0 23); do touch "$state/backups/202001${day}T${hour}0000Z-hourly.db"; done
done
for hour in $(seq -w 1 12); do touch "$state/backups/20200101T${hour}3000Z-deploy.db"; done
touch "$state/backups/20200101T000000Z-manual.db"
new=$(as_user game backup hourly)
left=$(ls "$state/backups")
check "24 hourly backups and older days are left" 36 "$(grep -c hourly <<<"$left")"
check "14 days are left" 14 "$(grep hourly <<<"$left" | cut -c 1-8 | sort -u | wc -l | tr -d ' ')"
check "the last one of a day stays" 20200108T230000Z-hourly.db "$(head -n 12 <<<"$left" | tail -n 1)"
check "10 from deploys are left" 10 "$(grep -c deploy <<<"$left")"
check "one made by hand stays" 1 "$(grep -c manual <<<"$left")"
check "the newest stays" 1 "$(grep -c "$new" <<<"$left")"
echo 20000101T000000Z >"$HOST/times"
as_user game backup hourly >/dev/null
check "a new one stays, even if the clock is wrong" 1 "$(ls "$state/backups" | grep -c ^2000)"

[ "$failed" = 0 ] || cat "$work/output"
exit "$failed"
