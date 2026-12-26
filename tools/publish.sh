#!/usr/bin/env bash
# Puts the game on the download page: the Windows version of the last good run of the workflow
# `windows` on main, and the Mac app of the same commit. Only Jake runs this, on his Mac. With
# --dry-run, it does everything except uploading. docs/deploy.md says more.
set -euo pipefail
cd "$(dirname "$0")/.."

fail() { echo "NOT PUBLISHED: $1" >&2 && exit 1; }
dry=
case "$*" in
  '') ;;
  --dry-run) dry=1 ;;
  *) echo "Usage: tools/publish.sh [--dry-run]" >&2 && exit 2 ;;
esac

site() { AWS_PAGER='' aws --profile "$GAME_AWS_PROFILE" "$@"; }
if [ -z "$dry" ]; then
  settings=$HOME/.config/game/publish.env
  names=(GAME_BUCKET GAME_DISTRIBUTION GAME_ADDRESS GAME_AWS_PROFILE)
  unset "${names[@]}"
  # shellcheck disable=SC1090
  [ ! -e "$settings" ] || . "$settings"
  for name in "${names[@]}"; do
    [ -n "${!name:-}" ] || fail "$name is missing. The file $settings has to set ${names[*]}"
  done
  # Before the long build.
  site sts get-caller-identity >/dev/null || fail "Sign in to AWS again for the profile in $settings"
fi

sha() { shasum -a 256 "$1" | cut -d ' ' -f 1; }
# Everything stays in here, so the game can be played and built meanwhile.
root=$PWD
work=$root/target/publish
mkdir -p "$work"
new=$(mktemp -d "$work/new.XXXXXX")
trap 'rm -rf "$new"' EXIT

git fetch --quiet origin main
runs=$(gh run list --workflow windows.yml --branch main --status success --limit 50 \
  --json databaseId,headSha --jq '.[] | "\(.databaseId) \(.headSha)"')
artifact=
while read -r run commit; do
  # Somebody else's copy of the repository can also have a branch called main.
  git merge-base --is-ancestor "$commit" origin/main 2>/dev/null || continue
  # A run at night is also good when it had nothing new to build. Then it has no file.
  artifact=$(gh api "repos/{owner}/{repo}/actions/runs/$run/artifacts" \
    --jq '.artifacts[] | select(.name == "Game.zip" and (.expired | not)) | "\(.id) \(.digest)"')
  [ -z "$artifact" ] || break
done <<<"$runs"
[ -n "$artifact" ] || fail "No good run of the workflow windows on main still has its file. Start one"
version=$(git rev-parse --short=8 "$commit")
date=$(LC_ALL=C git log -1 --date=format:'%e %B %Y' --format=%cd "$commit" | sed 's/^ *//')
echo "Version $version of $date" >&2

# The name says what is in the file, so another file never gets the same one.
add() { mv "$1" "$new/files/$2-$version-$(sha "$1" | cut -c 1-8).$3"; }
# A folder gets its place only when all in it is built and tested.
ready=$work/$commit
if [ ! -e "$ready" ]; then
  mkdir "$new/files" "$new/unzipped"
  read -r id digest <<<"$artifact"
  # The file as the workflow made it. `gh run download` would unpack it.
  gh api "repos/{owner}/{repo}/actions/artifacts/$id/zip" >"$new/windows.zip"
  [ "sha256:$(sha "$new/windows.zip")" = "$digest" ] || fail "The file for Windows did not arrive complete"

  # A copy of that commit. Only what was built from it before stays there, to be faster.
  source=$work/source
  mkdir -p "$source"
  find "$source" -mindepth 1 -maxdepth 1 ! -name target -exec rm -rf {} +
  # With the time of now (-m), so that Cargo builds everything again that may be different.
  git archive "$commit" | tar -x -m -C "$source"
  "$source/tools/mac-app.sh" >/dev/null
  zip=$source/target/mac-app/Game.zip
  ditto -x -k "$zip" "$new/unzipped"
  export GAME_PROGRAM=$new/unzipped/Game/Game.app/Contents/MacOS/Game
  (
    cd "$source"
    export CARGO_INCREMENTAL=0
    cargo test --workspace --locked
    # Also those that need a graphics card.
    cargo test --workspace --locked --test screenshot -- --include-ignored
  ) >&2

  "$GAME_PROGRAM" --figures landscape --screenshot "$new/picture.png" >&2
  sips -Z 1600 -s format jpeg -s formatOptions 70 "$new/picture.png" --out "$new/picture.jpg" >/dev/null
  add "$zip" Game-mac zip
  add "$new/windows.zip" Game-windows zip
  add "$new/picture.jpg" picture jpg
  mv "$new/files" "$ready"
fi

cd "$ready"
mac=$(ls Game-mac-*) windows=$(ls Game-windows-*) picture=$(ls picture-*)
files=("$mac" "$windows" "$picture")
for file in "${files[@]}"; do
  [[ $file == *-$version-$(sha "$file" | cut -c 1-8).* ]] || fail "$ready/$file was changed. Delete that folder"
done
sed -e "s/{{MAC}}/$mac/; s/{{WINDOWS}}/$windows/; s/{{PICTURE}}/$picture/" \
  -e "s/{{VERSION}}/$version/; s/{{DATE}}/$date/" \
  -e "s/{{MAC_SHA}}/$(sha "$mac")/; s/{{WINDOWS_SHA}}/$(sha "$windows")/" \
  "$root/tools/download-page.html" >index.html
if grep '{{[A-Z]' index.html >&2; then fail "The page is not filled in"; fi
if [ -n "$dry" ]; then
  echo "Nothing was uploaded. The page and its files are in $ready" >&2
  exit
fi

# The site also holds the files of others. This is the only place that writes to it, and it does so
# only in the folder game.
put() { site s3api put-object --bucket "$GAME_BUCKET" --key "game/$1" --body "$1" "${@:2}" >/dev/null; }
sum() { openssl dgst -sha256 -binary "$1" | base64; }
is_there() {
  local found
  found=$(site s3api head-object --bucket "$GAME_BUCKET" --key "game/$1" --checksum-mode ENABLED \
    --query '[ContentLength, ChecksumSHA256]' --output text) || return
  [ "$found" = "$(wc -c <"$1" | tr -d ' ')"$'\t'"$(sum "$1")" ]
}
for file in "${files[@]}"; do
  # From an earlier try.
  if is_there "$file" 2>/dev/null; then continue; fi
  case $file in
    *.zip) type=(--content-type application/zip --content-disposition 'attachment; filename="Game.zip"') ;;
    *) type=(--content-type image/jpeg) ;;
  esac
  # S3 refuses to replace a file, and one that arrives damaged.
  put "$file" "${type[@]}" --if-none-match '*' --checksum-sha256 "$(sum "$file")" \
    --cache-control 'public, max-age=31536000, immutable' || fail "$file was not uploaded. The page is as before"
done
for file in "${files[@]}"; do
  is_there "$file" || fail "$file did not arrive complete. The page is as before"
done
put index.html --content-type 'text/html; charset=utf-8' --cache-control 'public, max-age=60' ||
  fail "The page was not uploaded, so it is as before"
echo "Published: ${GAME_ADDRESS%/}/game/index.html"
site cloudfront create-invalidation --distribution-id "$GAME_DISTRIBUTION" --paths /game/index.html >/dev/null || {
  echo "Some people may see the old page for a minute, because the cache was not emptied" >&2
  exit 1
}
