#!/usr/bin/env bash
# Tests tools/publish.sh with stand-ins for AWS, GitHub and the build.
set -uo pipefail
cd "$(dirname "$0")/.."

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
# Without a name of a file, some programs would wait for text.
exec </dev/null
unset GAME_PROGRAM
export WORK=$work HOME=$work/home PATH=$work/bin:$PATH
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1
export GIT_AUTHOR_NAME=a GIT_AUTHOR_EMAIL=a@example.com GIT_COMMITTER_NAME=a GIT_COMMITTER_EMAIL=a@example.com
bucket=$work/s3/example-bucket
repo=$work/repo
mkdir -p "$work/bin" "$HOME/.config/game" "$bucket/game" "$repo/tools"
cp tools/publish.sh tools/download-page.html "$repo/tools/"

stub() {
  { echo '#!/usr/bin/env bash' && cat; } >"$1"
  chmod +x "$1"
}
# "Builds" a zip file that is different each time, as a real one is.
stub "$repo/tools/mac-app.sh" <<'STUB'
cd "$(dirname "$0")/.."
echo "$PWD" >>"$WORK/builds"
mkdir -p target/mac-app
echo "mac $(cat code) $RANDOM$RANDOM" >target/mac-app/Game.zip
STUB
stub "$work/bin/ditto" <<'STUB'
program=$4/Game/Game.app/Contents/MacOS/Game
mkdir -p "$(dirname "$program")"
printf '#!/usr/bin/env bash\necho picture >"${!#}"\n' >"$program"
chmod +x "$program"
STUB
stub "$work/bin/cargo" <<'STUB'
echo "$* with ${GAME_PROGRAM##*/unzipped/}" >>"$WORK/tests"
[ "${TESTS:-}" != fail ]
STUB
stub "$work/bin/sips" <<<'cp "${@: -3:1}" "${!#}"'
# Run 3 was good without building anything, and run 4 is from somebody else's main.
stub "$work/bin/gh" <<'STUB'
case "$*" in
  "run list "*--branch\ main*--status\ success*)
    printf '%s\n' "4 1111111111111111111111111111111111111111" "3 $(cat "$WORK/commit")" "2 $(cat "$WORK/commit")" ;;
  *runs/2/artifacts*) echo "22 sha256:$(shasum -a 256 "$WORK/windows.zip" | cut -d ' ' -f 1)" ;;
  *runs/3/artifacts*) ;;
  *artifacts/22/zip) [ "${GITHUB:-}" = damaged ] && echo half || cat "$WORK/windows.zip" ;;
  *) echo "unexpected: gh $*" >&2 && exit 1 ;;
esac
STUB
# Keeps files in a folder. UPLOAD=<part of a name> fails for that file, and DAMAGE=<part> loses its end.
stub "$work/bin/aws" <<'STUB'
[ "$1 $2" = "--profile example-profile" ] || exit 1
shift 2
command="$1 $2"
all="$*"
shift 2
while [ $# -gt 0 ]; do
  case $1 in
    --bucket) bucket=$2 ;;
    --key) key=$2 ;;
    --body) body=$2 ;;
    --if-none-match) new=1 ;;
  esac
  shift
done
file=$WORK/s3/${bucket:-}/${key:-}
case $command in
  "sts get-caller-identity") [ "${SIGNED_IN:-1}" = 1 ] ;;
  "s3api head-object")
    [ -e "$file" ] || exit 254
    printf '%s\t%s\n' "$(wc -c <"$file" | tr -d ' ')" "$(openssl dgst -sha256 -binary "$file" | base64)" ;;
  "s3api put-object")
    echo "$all" >>"$WORK/puts"
    [ -z "${UPLOAD:-}" ] || [[ $key != *$UPLOAD* ]] || exit 1
    [ -z "${new:-}" ] || [ ! -e "$file" ] || exit 254
    [ -n "${DAMAGE:-}" ] && [[ $key == *$DAMAGE* ]] && echo half >"$file" || cp "$body" "$file" ;;
  "cloudfront create-invalidation") echo "$all" >>"$WORK/puts" && [ "${CACHE:-}" != fail ] ;;
  *) echo "unexpected: aws $command" >&2 && exit 1 ;;
esac
STUB

failed=0
check() {
  if [ "$2" = "$3" ]; then return; fi
  echo "FAIL: $1: expected '$2', got '$3'"
  failed=1
}
commit() {
  echo "$1" >"$repo/code"
  git -C "$repo" add -A && git -C "$repo" commit -qm "$1"
  git -C "$repo" rev-parse HEAD >"$work/commit"
  echo "windows $1" >"$work/windows.zip"
}
publish() {
  rm -f "$work/puts"
  "$repo/tools/publish.sh" "$@" >"$work/output" 2>&1 && echo done || echo failed
}
page() { cat "$bucket/game/index.html"; }
# What was sent to AWS, in order, without versions.
sent() { sed -En 's/.* --key ([^ ]*) .*/\1/p; s/.*(--paths .*)/\1/p' "$work/puts" 2>/dev/null | sed -E 's/-[0-9a-f]{8}//g' | tr '\n' ' '; }
files="game/Game-mac.zip game/Game-windows.zip game/picture.jpg "

git init -q -b main "$repo"
echo /target >"$repo/.gitignore"
git -C "$repo" remote add origin "$repo"
commit one
echo old >"$bucket/game/index.html"
echo "somebody else's" >"$bucket/index.html"

check "without settings it stops" failed "$(publish)"
for name in GAME_BUCKET GAME_DISTRIBUTION GAME_ADDRESS GAME_AWS_PROFILE; do
  check "and names $name" 1 "$(grep -c "publish.env has to set .*$name" "$work/output")"
done
check "an unknown option is refused" failed "$(publish --dryrun)"
check "a dry run needs no settings" done "$(publish --dry-run)"
check "it uploads nothing" "" "$(sent)"
app=Game/Game.app/Contents/MacOS/Game
check "it tests everything, and the app with a graphics card" "test --workspace --locked with $app
test --workspace --locked --test screenshot -- --include-ignored with $app" "$(cat "$work/tests")"
ready=$repo/target/publish/$(cat "$work/commit")
check "it leaves the page and its files" "Game-mac Game-windows index.html picture " "$(ls "$ready" | sed 's/-[0-9a-f]\{8\}.*//' | tr '\n' ' ')"
check "the file for Windows is the one of the workflow" "windows one" "$(cat "$ready"/Game-windows-*)"

cat >"$HOME/.config/game/publish.env" <<'SETTINGS'
GAME_BUCKET=example-bucket
GAME_DISTRIBUTION=EXAMPLE
GAME_ADDRESS=https://downloads.example.com
GAME_AWS_PROFILE=example-profile
SETTINGS
check "a dry run uploads nothing even with settings" "done " "$(set -a && . "$HOME/.config/game/publish.env" && publish --dry-run) $(sent)"
check "it stops without a sign-in" failed "$(SIGNED_IN=0 publish)"
for part in Game-mac Game-windows picture; do
  check "a failed upload of $part" failed "$(UPLOAD=$part publish)"
  check "leaves the page after $part" "old" "$(page)"
  check "nothing is sent for the page after $part" 0 "$(sent | grep -c index)"
done
check "a picture that arrives damaged" "failed old" "$(DAMAGE=picture publish) $(page)"
check "is not replaced" "failed old half" "$(publish) $(page) $(cat "$bucket/game/"picture-*)"
rm "$bucket/game/"*-*
check "a failed upload of the page" "failed old" "$(UPLOAD=index publish) $(page)"
rm "$bucket/game/"*-*

check "it publishes" done "$(publish)"
check "the page comes last, and nothing is outside game/" "${files}game/index.html --paths /game/index.html " "$(sent)"
check "it says where" 1 "$(grep -c '^Published: https://downloads.example.com/game/index.html$' "$work/output")"
check "nobody else's file changed" "somebody else's" "$(cat "$bucket/index.html")"
check "all of it was built once" 1 "$(wc -l <"$work/builds" | tr -d ' ')"
check "files stay in the cache, and are never replaced" 3 "$(grep -c -- "--if-none-match \* --checksum-sha256 [^ ]\{44\} .*max-age=31536000, immutable" "$work/puts")"
check "they are saved as Game.zip" 2 "$(grep -c 'application/zip --content-disposition attachment; filename="Game.zip"' "$work/puts")"
check "the page does not stay in the cache" 1 "$(grep -c 'text/html; charset=utf-8 .*max-age=60$' "$work/puts")"
check "the page shows the picture" 1 "$(page | grep -c "src=\"$(cd "$bucket/game" && ls picture-*)\"")"
for system in Mac Windows; do
  file=$(ls "$bucket/game/Game-$(tr MW mw <<<"$system")"-*)
  check "the button for $system" 1 "$(page | grep -c "href=\"${file##*/}\">For $system<")"
  check "the checksum for $system" 1 "$(page | grep -c "for $system <code>$(shasum -a 256 "$file" | cut -d ' ' -f 1)<")"
done
check "again, it only sends the page" "done game/index.html --paths /game/index.html " "$(publish) $(sent)"
check "a cache that is not emptied is reported" failed "$(CACHE=fail publish)"
echo changed >>"$(ls "$ready"/Game-mac-*)"
check "a finished file that was changed is not used" "failed " "$(publish) $(sent)"

before=$(cd "$bucket/game" && shasum *-*)
first=$(page)
commit two
check "failed tests" "failed " "$(TESTS=fail publish) $(sent)"
check "a file for Windows that arrives damaged" "failed " "$(GITHUB=damaged publish) $(sent)"
check "leave the page" "$first" "$(page)"
echo changed >"$repo/code"
check "the next version" "done $files" "$(publish) $(sent | sed 's#game/index.*##')"
check "has what was committed" "mac two" "$(cut -d ' ' -f 1,2 "$bucket/game/Game-mac-$(cut -c 1-8 "$work/commit")"-*)"
check "the files here are as before" "changed" "$(cat "$repo/code")"
check "the old version stays" "$before" "$(cd "$bucket/game" && shasum $(cut -c 43- <<<"$before"))"

[ "$failed" = 0 ] || cat "$work/output"
exit "$failed"
